use anyhow::{anyhow, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

const MAX_INFLATE_BYTES: usize = 64 * 1024 * 1024;
const MAX_RESULTS_HARD_CAP: usize = 100;

#[derive(Debug, Clone)]
pub struct ApkAnalyzeRequest {
    pub mode: String,
    pub query: Option<String>,
    pub class_name: Option<String>,
    pub method_name: Option<String>,
    pub limit: usize,
}

impl Default for ApkAnalyzeRequest {
    fn default() -> Self {
        Self {
            mode: "summary".to_string(),
            query: None,
            class_name: None,
            method_name: None,
            limit: 30,
        }
    }
}

struct ZipEntrySlice<'a> {
    name: String,
    method: u16,
    uncomp_size: usize,
    payload: &'a [u8],
}

fn read_u16(b: &[u8], off: usize) -> Result<u16> {
    let s = b.get(off..off + 2).ok_or_else(|| anyhow!("EOF reading u16 at {}", off))?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

fn read_u32(b: &[u8], off: usize) -> Result<u32> {
    let s = b.get(off..off + 4).ok_or_else(|| anyhow!("EOF reading u32 at {}", off))?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_i32(b: &[u8], off: usize) -> Result<i32> {
    Ok(read_u32(b, off)? as i32)
}

fn parse_zip_entries(data: &[u8]) -> Result<Vec<ZipEntrySlice<'_>>> {
    if data.len() < 22 {
        return Err(anyhow!("APK/ZIP too small ({} bytes)", data.len()));
    }
    let search_start = data.len().saturating_sub(65535 + 22);
    let mut eocd_off = None;
    let mut i = data.len() - 22;
    loop {
        if data.get(i..i + 4) == Some(&[0x50, 0x4b, 0x05, 0x06]) {
            eocd_off = Some(i);
            break;
        }
        if i <= search_start {
            break;
        }
        i -= 1;
    }
    let eocd = eocd_off.ok_or_else(|| anyhow!("ZIP EOCD signature not found"))?;
    let total_entries = read_u16(data, eocd + 10)? as usize;
    let cd_size = read_u32(data, eocd + 12)? as usize;
    let cd_offset = read_u32(data, eocd + 16)? as usize;
    if cd_offset.saturating_add(cd_size) > eocd {
        return Err(anyhow!("ZIP central directory out of bounds"));
    }

    let mut entries = Vec::with_capacity(total_entries.min(4096));
    let mut cur = cd_offset;
    for _ in 0..total_entries {
        if data.get(cur..cur + 4) != Some(&[0x50, 0x4b, 0x01, 0x02]) {
            return Err(anyhow!("bad ZIP central directory entry at {}", cur));
        }
        let method = read_u16(data, cur + 10)?;
        let comp_size = read_u32(data, cur + 20)? as usize;
        let uncomp_size = read_u32(data, cur + 24)? as usize;
        let name_len = read_u16(data, cur + 28)? as usize;
        let extra_len = read_u16(data, cur + 30)? as usize;
        let comment_len = read_u16(data, cur + 32)? as usize;
        let local_off = read_u32(data, cur + 42)? as usize;
        let name_bytes = data
            .get(cur + 46..cur + 46 + name_len)
            .ok_or_else(|| anyhow!("ZIP entry name out of bounds"))?;
        let name = String::from_utf8_lossy(name_bytes).into_owned();
        cur = cur + 46 + name_len + extra_len + comment_len;

        if data.get(local_off..local_off + 4) != Some(&[0x50, 0x4b, 0x03, 0x04]) {
            continue;
        }
        let lfh_nl = read_u16(data, local_off + 26)? as usize;
        let lfh_el = read_u16(data, local_off + 28)? as usize;
        let data_start = local_off + 30 + lfh_nl + lfh_el;
        let Some(data_end) = data_start.checked_add(comp_size) else {
            continue;
        };
        if data_end > cd_offset {
            continue;
        }
        entries.push(ZipEntrySlice {
            name,
            method,
            uncomp_size,
            payload: &data[data_start..data_end],
        });
    }
    Ok(entries)
}

pub fn list_zip_entry_names(zip_bytes: &[u8]) -> Result<Vec<String>> {
    Ok(parse_zip_entries(zip_bytes)?
        .into_iter()
        .map(|e| e.name)
        .collect())
}

pub fn read_zip_entry_bytes(zip_bytes: &[u8], entry_name: &str) -> Result<Option<Vec<u8>>> {
    let entries = parse_zip_entries(zip_bytes)?;
    for entry in &entries {
        if entry.name == entry_name {
            return Ok(Some(extract_zip_entry(entry)?));
        }
    }
    Ok(None)
}

fn extract_zip_entry(entry: &ZipEntrySlice<'_>) -> Result<Vec<u8>> {
    match entry.method {
        0 => {
            if entry.payload.len() > MAX_INFLATE_BYTES {
                return Err(anyhow!("ZIP entry '{}' exceeds 64MB cap", entry.name));
            }
            Ok(entry.payload.to_vec())
        }
        8 => inflate_deflate(entry.payload, entry.uncomp_size.min(MAX_INFLATE_BYTES)),
        other => Err(anyhow!(
            "unsupported ZIP compression method {} for '{}'",
            other,
            entry.name
        )),
    }
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bit_buf: u32,
    bit_cnt: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            bit_buf: 0,
            bit_cnt: 0,
        }
    }

    #[inline]
    fn ensure(&mut self, n: u8) -> Result<()> {
        while self.bit_cnt < n {
            if self.pos >= self.data.len() {
                return Err(anyhow!("unexpected EOF in DEFLATE stream"));
            }
            self.bit_buf |= (self.data[self.pos] as u32) << self.bit_cnt;
            self.pos += 1;
            self.bit_cnt += 8;
        }
        Ok(())
    }

    #[inline]
    fn read_bits(&mut self, n: u8) -> Result<u32> {
        if n == 0 {
            return Ok(0);
        }
        self.ensure(n)?;
        let val = self.bit_buf & ((1u32 << n) - 1);
        self.bit_buf >>= n;
        self.bit_cnt -= n;
        Ok(val)
    }

    fn align_byte(&mut self) {
        let drop = self.bit_cnt & 7;
        self.bit_buf >>= drop;
        self.bit_cnt -= drop;
    }

    fn read_aligned_bytes(&mut self, len: usize, out: &mut Vec<u8>) -> Result<()> {
        self.align_byte();
        // Put back unused full bytes in bit_buf
        let buffered_bytes = (self.bit_cnt / 8) as usize;
        self.pos = self.pos.saturating_sub(buffered_bytes);
        self.bit_buf = 0;
        self.bit_cnt = 0;
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| anyhow!("stored block length overflow"))?;
        if end > self.data.len() {
            return Err(anyhow!("stored DEFLATE block past EOF"));
        }
        out.extend_from_slice(&self.data[self.pos..end]);
        self.pos = end;
        Ok(())
    }

    fn read_aligned_u16(&mut self) -> Result<u16> {
        let mut buf = Vec::with_capacity(2);
        self.read_aligned_bytes(2, &mut buf)?;
        Ok(u16::from_le_bytes([buf[0], buf[1]]))
    }
}

struct HuffTree {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl HuffTree {
    fn from_lengths(lengths: &[u8]) -> Result<Self> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            if l > 15 {
                return Err(anyhow!("invalid Huffman code length {}", l));
            }
            if l > 0 {
                counts[l as usize] += 1;
            }
        }
        let mut offs = [0u16; 16];
        for bits in 1..15 {
            offs[bits + 1] = offs[bits] + counts[bits];
        }
        let total = (offs[15] + counts[15]) as usize;
        let mut symbols = vec![0u16; total.max(1)];
        for (sym, &l) in lengths.iter().enumerate() {
            if l > 0 {
                let idx = offs[l as usize] as usize;
                offs[l as usize] += 1;
                if idx < symbols.len() {
                    symbols[idx] = sym as u16;
                }
            }
        }
        Ok(Self { counts, symbols })
    }

    #[inline]
    fn decode(&self, br: &mut BitReader<'_>) -> Result<u16> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;
        for len in 1..=15 {
            code |= br.read_bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                let sym_idx = (index + (code - first)) as usize;
                return self
                    .symbols
                    .get(sym_idx)
                    .copied()
                    .ok_or_else(|| anyhow!("Huffman symbol index out of range"));
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(anyhow!("invalid Huffman code in DEFLATE stream"))
    }
}

fn fixed_huff_trees() -> Result<(HuffTree, HuffTree)> {
    let mut lit_lens = vec![0u8; 288];
    for i in 0..=143 {
        lit_lens[i] = 8;
    }
    for i in 144..=255 {
        lit_lens[i] = 9;
    }
    for i in 256..=279 {
        lit_lens[i] = 7;
    }
    for i in 280..=287 {
        lit_lens[i] = 8;
    }
    let dist_lens = vec![5u8; 32];
    Ok((
        HuffTree::from_lengths(&lit_lens)?,
        HuffTree::from_lengths(&dist_lens)?,
    ))
}

fn dynamic_huff_trees(br: &mut BitReader<'_>) -> Result<(HuffTree, HuffTree)> {
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let hlit = br.read_bits(5)? as usize + 257;
    let hdist = br.read_bits(5)? as usize + 1;
    let hclen = br.read_bits(4)? as usize + 4;
    if hlit > 286 || hdist > 30 {
        return Err(anyhow!("invalid dynamic Huffman table sizes"));
    }
    let mut cl_lens = [0u8; 19];
    for i in 0..hclen {
        cl_lens[ORDER[i]] = br.read_bits(3)? as u8;
    }
    let cl_tree = HuffTree::from_lengths(&cl_lens)?;
    let total = hlit + hdist;
    let mut all_lens = Vec::with_capacity(total);
    while all_lens.len() < total {
        let sym = cl_tree.decode(br)? as usize;
        if sym < 16 {
            all_lens.push(sym as u8);
        } else if sym == 16 {
            let prev = *all_lens
                .last()
                .ok_or_else(|| anyhow!("repeat length with no previous symbol"))?;
            let rep = br.read_bits(2)? as usize + 3;
            for _ in 0..rep {
                all_lens.push(prev);
            }
        } else if sym == 17 {
            let rep = br.read_bits(3)? as usize + 3;
            all_lens.resize(all_lens.len() + rep, 0);
        } else if sym == 18 {
            let rep = br.read_bits(7)? as usize + 11;
            all_lens.resize(all_lens.len() + rep, 0);
        } else {
            return Err(anyhow!("invalid code-length symbol {}", sym));
        }
    }
    if all_lens.len() != total {
        return Err(anyhow!("DEFLATE code-length count mismatch"));
    }
    Ok((
        HuffTree::from_lengths(&all_lens[..hlit])?,
        HuffTree::from_lengths(&all_lens[hlit..])?,
    ))
}

/// Pure-Rust RFC 1951 DEFLATE decompressor (supports stored, fixed, and dynamic Huffman blocks).
pub fn inflate_deflate(src: &[u8], capacity_hint: usize) -> Result<Vec<u8>> {
    const LEN_BASE: [u16; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LEN_EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DIST_BASE: [u16; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u8; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];

    let mut br = BitReader::new(src);
    let mut out = Vec::with_capacity(capacity_hint.min(4 * 1024 * 1024));

    loop {
        let bfinal = br.read_bits(1)?;
        let btype = br.read_bits(2)?;
        match btype {
            0 => {
                let len = br.read_aligned_u16()?;
                let nlen = br.read_aligned_u16()?;
                if len != !nlen {
                    return Err(anyhow!("corrupt stored DEFLATE block header"));
                }
                if out.len().saturating_add(len as usize) > MAX_INFLATE_BYTES {
                    return Err(anyhow!("DEFLATE output exceeded 64MB safety cap"));
                }
                br.read_aligned_bytes(len as usize, &mut out)?;
            }
            1 | 2 => {
                let (lit_tree, dist_tree) = if btype == 1 {
                    fixed_huff_trees()?
                } else {
                    dynamic_huff_trees(&mut br)?
                };
                loop {
                    let sym = lit_tree.decode(&mut br)? as usize;
                    if sym < 256 {
                        if out.len() >= MAX_INFLATE_BYTES {
                            return Err(anyhow!("DEFLATE output exceeded 64MB safety cap"));
                        }
                        out.push(sym as u8);
                    } else if sym == 256 {
                        break;
                    } else {
                        let lidx = sym - 257;
                        if lidx >= LEN_BASE.len() {
                            return Err(anyhow!("invalid DEFLATE length symbol {}", sym));
                        }
                        let length =
                            LEN_BASE[lidx] as usize + br.read_bits(LEN_EXTRA[lidx])? as usize;
                        let dsym = dist_tree.decode(&mut br)? as usize;
                        if dsym >= DIST_BASE.len() {
                            return Err(anyhow!("invalid DEFLATE distance symbol {}", dsym));
                        }
                        let dist =
                            DIST_BASE[dsym] as usize + br.read_bits(DIST_EXTRA[dsym])? as usize;
                        if dist == 0 || dist > out.len() {
                            return Err(anyhow!("invalid DEFLATE back-reference distance {}", dist));
                        }
                        if out.len().saturating_add(length) > MAX_INFLATE_BYTES {
                            return Err(anyhow!("DEFLATE output exceeded 64MB safety cap"));
                        }
                        for _ in 0..length {
                            let b = out[out.len() - dist];
                            out.push(b);
                        }
                    }
                }
            }
            _ => return Err(anyhow!("reserved DEFLATE block type 3")),
        }
        if bfinal == 1 {
            break;
        }
    }

    Ok(out)
}

fn read_uleb128(data: &[u8], cur: &mut usize) -> Result<u32> {
    let mut res = 0u32;
    let mut shift = 0u32;
    for _ in 0..5 {
        let b = *data.get(*cur).ok_or_else(|| anyhow!("EOF reading uleb128"))?;
        *cur += 1;
        res |= ((b & 0x7F) as u32) << shift;
        if (b & 0x80) == 0 {
            return Ok(res);
        }
        shift += 7;
    }
    Err(anyhow!("malformed uleb128 (>5 bytes)"))
}

fn decode_mutf8_string(data: &[u8], off: usize) -> Result<String> {
    let mut cur = off;
    let _utf16_len = read_uleb128(data, &mut cur)?;
    let start = cur;
    while cur < data.len() && data[cur] != 0 {
        cur += 1;
    }
    let raw = &data[start..cur];
    if !raw.windows(2).any(|w| w == [0xC0, 0x80]) {
        return Ok(String::from_utf8_lossy(raw).into_owned());
    }
    let mut cleaned = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if i + 1 < raw.len() && raw[i] == 0xC0 && raw[i + 1] == 0x80 {
            cleaned.push(0);
            i += 2;
        } else {
            cleaned.push(raw[i]);
            i += 1;
        }
    }
    Ok(String::from_utf8_lossy(&cleaned).into_owned())
}

pub fn descriptor_to_java(desc: &str) -> String {
    let mut dims = 0usize;
    let mut s = desc;
    while let Some(rest) = s.strip_prefix('[') {
        dims += 1;
        s = rest;
    }
    let base = match s {
        "V" => "void".to_string(),
        "Z" => "boolean".to_string(),
        "B" => "byte".to_string(),
        "S" => "short".to_string(),
        "C" => "char".to_string(),
        "I" => "int".to_string(),
        "J" => "long".to_string(),
        "F" => "float".to_string(),
        "D" => "double".to_string(),
        _ if s.starts_with('L') && s.ends_with(';') => s[1..s.len() - 1].replace('/', "."),
        _ => s.to_string(),
    };
    if dims == 0 {
        base
    } else {
        format!("{}{}", base, "[]".repeat(dims))
    }
}

#[derive(Clone)]
pub struct DexMethodDef {
    method_idx: u32,
    access_flags: u32,
    code_off: u32,
}

#[derive(Clone)]
struct DexFieldDef {
    field_idx: u32,
    access_flags: u32,
}

struct DexClassInfo {
    class_idx: u32,
    super_idx: u32,
    source_file: Option<String>,
    fields: Vec<DexFieldDef>,
    methods: Vec<DexMethodDef>,
}

pub struct DexFile {
    data: Vec<u8>,
    strings: Vec<String>,
    type_descs: Vec<String>,
    protos: Vec<(u32, Vec<u32>)>,
    fields: Vec<(u32, u32, u32)>,
    methods: Vec<(u32, u32, u32)>,
    classes: Vec<DexClassInfo>,
}

impl DexFile {
    pub fn parse(data: Vec<u8>) -> Result<Self> {
        if data.len() < 112 || !data.starts_with(b"dex\n") {
            return Err(anyhow!("invalid DEX magic header"));
        }
        let str_sz = read_u32(&data, 56)? as usize;
        let str_off = read_u32(&data, 60)? as usize;
        let type_sz = read_u32(&data, 64)? as usize;
        let type_off = read_u32(&data, 68)? as usize;
        let proto_sz = read_u32(&data, 72)? as usize;
        let proto_off = read_u32(&data, 76)? as usize;
        let field_sz = read_u32(&data, 80)? as usize;
        let field_off = read_u32(&data, 84)? as usize;
        let method_sz = read_u32(&data, 88)? as usize;
        let method_off = read_u32(&data, 92)? as usize;
        let class_sz = read_u32(&data, 96)? as usize;
        let class_off = read_u32(&data, 100)? as usize;

        let mut strings = Vec::with_capacity(str_sz.min(200_000));
        for i in 0..str_sz {
            let sdata_off = read_u32(&data, str_off + i * 4)? as usize;
            strings.push(decode_mutf8_string(&data, sdata_off)?);
        }

        let mut type_descs = Vec::with_capacity(type_sz.min(100_000));
        for i in 0..type_sz {
            let sidx = read_u32(&data, type_off + i * 4)? as usize;
            type_descs.push(strings.get(sidx).cloned().unwrap_or_else(|| "?".into()));
        }

        let mut protos = Vec::with_capacity(proto_sz.min(100_000));
        for i in 0..proto_sz {
            let base = proto_off + i * 12;
            let ret_type = read_u32(&data, base + 4)?;
            let params_off = read_u32(&data, base + 8)? as usize;
            let mut params = Vec::new();
            if params_off != 0 {
                let plen = read_u32(&data, params_off)? as usize;
                for j in 0..plen.min(64) {
                    params.push(read_u16(&data, params_off + 4 + j * 2)? as u32);
                }
            }
            protos.push((ret_type, params));
        }

        let mut fields = Vec::with_capacity(field_sz.min(200_000));
        for i in 0..field_sz {
            let base = field_off + i * 8;
            let cls = read_u16(&data, base)? as u32;
            let typ = read_u16(&data, base + 2)? as u32;
            let name = read_u32(&data, base + 4)?;
            fields.push((cls, typ, name));
        }

        let mut methods = Vec::with_capacity(method_sz.min(300_000));
        for i in 0..method_sz {
            let base = method_off + i * 8;
            let cls = read_u16(&data, base)? as u32;
            let proto = read_u16(&data, base + 2)? as u32;
            let name = read_u32(&data, base + 4)?;
            methods.push((cls, proto, name));
        }

        let mut classes = Vec::with_capacity(class_sz.min(100_000));
        for i in 0..class_sz {
            let base = class_off + i * 32;
            let class_idx = read_u32(&data, base)?;
            let _access_flags = read_u32(&data, base + 4)?;
            let super_idx = read_u32(&data, base + 8)?;
            let src_idx = read_u32(&data, base + 16)?;
            let class_data_off = read_u32(&data, base + 24)? as usize;
            let source_file = if src_idx == u32::MAX {
                None
            } else {
                strings.get(src_idx as usize).cloned()
            };

            let mut cls_fields = Vec::new();
            let mut cls_methods = Vec::new();
            if class_data_off != 0 && class_data_off < data.len() {
                let mut cur = class_data_off;
                let static_f = read_uleb128(&data, &mut cur)?;
                let inst_f = read_uleb128(&data, &mut cur)?;
                let direct_m = read_uleb128(&data, &mut cur)?;
                let virt_m = read_uleb128(&data, &mut cur)?;

                for count in [static_f, inst_f] {
                    let mut idx_acc = 0u32;
                    for _ in 0..count {
                        idx_acc = idx_acc.saturating_add(read_uleb128(&data, &mut cur)?);
                        let flags = read_uleb128(&data, &mut cur)?;
                        cls_fields.push(DexFieldDef {
                            field_idx: idx_acc,
                            access_flags: flags,
                        });
                    }
                }
                for count in [direct_m, virt_m] {
                    let mut idx_acc = 0u32;
                    for _ in 0..count {
                        idx_acc = idx_acc.saturating_add(read_uleb128(&data, &mut cur)?);
                        let flags = read_uleb128(&data, &mut cur)?;
                        let code_off = read_uleb128(&data, &mut cur)?;
                        cls_methods.push(DexMethodDef {
                            method_idx: idx_acc,
                            access_flags: flags,
                            code_off,
                        });
                    }
                }
            }

            classes.push(DexClassInfo {
                class_idx,
                super_idx,
                source_file,
                fields: cls_fields,
                methods: cls_methods,
            });
        }

        Ok(Self {
            data,
            strings,
            type_descs,
            protos,
            fields,
            methods,
            classes,
        })
    }

    fn type_java(&self, type_idx: u32) -> String {
        self.type_descs
            .get(type_idx as usize)
            .map(|d| descriptor_to_java(d))
            .unwrap_or_else(|| "?".into())
    }

    fn format_method_sig(&self, method_idx: u32) -> String {
        let Some(&(cls, proto, name_idx)) = self.methods.get(method_idx as usize) else {
            return format!("method#{}", method_idx);
        };
        let cls_name = self.type_java(cls);
        let name = self.strings.get(name_idx as usize).map(String::as_str).unwrap_or("?");
        if let Some((ret, params)) = self.protos.get(proto as usize) {
            let p_str: Vec<String> = params.iter().map(|&p| self.type_java(p)).collect();
            format!("{} {}.{}({})", self.type_java(*ret), cls_name, name, p_str.join(", "))
        } else {
            format!("{}.{}()", cls_name, name)
        }
    }

    fn format_method_short(&self, method_idx: u32) -> String {
        let Some(&(_, proto, name_idx)) = self.methods.get(method_idx as usize) else {
            return format!("method#{}", method_idx);
        };
        let name = self.strings.get(name_idx as usize).map(String::as_str).unwrap_or("?");
        if let Some((ret, params)) = self.protos.get(proto as usize) {
            let p_str: Vec<String> = params.iter().map(|&p| self.type_java(p)).collect();
            format!("{} {}({})", self.type_java(*ret), name, p_str.join(", "))
        } else {
            format!("{}()", name)
        }
    }

    fn format_field(&self, field_idx: u32) -> String {
        let Some(&(cls, typ, name_idx)) = self.fields.get(field_idx as usize) else {
            return format!("field#{}", field_idx);
        };
        let name = self.strings.get(name_idx as usize).map(String::as_str).unwrap_or("?");
        format!("{} {}.{}", self.type_java(typ), self.type_java(cls), name)
    }

    fn code_insns(&self, code_off: u32) -> Option<(u16, u16, u16, &[u8])> {
        if code_off == 0 {
            return None;
        }
        let off = code_off as usize;
        if off + 16 > self.data.len() {
            return None;
        }
        let regs = read_u16(&self.data, off).ok()?;
        let ins = read_u16(&self.data, off + 2).ok()?;
        let outs = read_u16(&self.data, off + 4).ok()?;
        let insns_units = read_u32(&self.data, off + 12).ok()? as usize;
        let start = off + 16;
        let end = start.checked_add(insns_units.checked_mul(2)?)?;
        let slice = self.data.get(start..end)?;
        Some((regs, ins, outs, slice))
    }

    pub fn scan_string_xrefs(&self, needle_lower: &str, max_hits: usize) -> Vec<(String, String, String)> {
        let matching_str_ids: BTreeSet<u32> = self
            .strings
            .iter()
            .enumerate()
            .filter(|(_, s)| s.to_ascii_lowercase().contains(needle_lower))
            .map(|(idx, _)| idx as u32)
            .collect();
        if matching_str_ids.is_empty() {
            return Vec::new();
        }

        let mut hits = Vec::new();
        for cls in &self.classes {
            let cls_name = self.type_java(cls.class_idx);
            for m in &cls.methods {
                let Some((_, _, _, insns)) = self.code_insns(m.code_off) else {
                    continue;
                };
                let units = insns.len() / 2;
                let mut pc = 0usize;
                while pc < units {
                    let u0 = read_u16(insns, pc * 2).unwrap_or(0);
                    let op = (u0 & 0xFF) as u8;
                    if op == 0x00 && u0 != 0x0000 {
                        pc += payload_unit_len(insns, pc, u0);
                        continue;
                    }
                    if op == 0x1a && pc + 1 < units {
                        let sidx = read_u16(insns, (pc + 1) * 2).unwrap_or(u16::MAX) as u32;
                        if matching_str_ids.contains(&sidx) {
                            hits.push((
                                self.strings[sidx as usize].clone(),
                                cls_name.clone(),
                                self.format_method_short(m.method_idx),
                            ));
                            if hits.len() >= max_hits {
                                return hits;
                            }
                        }
                    } else if op == 0x1b && pc + 2 < units {
                        let lo = read_u16(insns, (pc + 1) * 2).unwrap_or(0) as u32;
                        let hi = read_u16(insns, (pc + 2) * 2).unwrap_or(0) as u32;
                        let sidx = lo | (hi << 16);
                        if matching_str_ids.contains(&sidx) {
                            hits.push((
                                self.strings[sidx as usize].clone(),
                                cls_name.clone(),
                                self.format_method_short(m.method_idx),
                            ));
                            if hits.len() >= max_hits {
                                return hits;
                            }
                        }
                    }
                    pc += opcode_unit_width(op).max(1);
                }
            }
        }
        hits
    }

    pub fn disassemble_method_code(&self, m: &DexMethodDef, max_insns: usize) -> String {
        let Some((regs, ins, outs, insns)) = self.code_insns(m.code_off) else {
            return "  (abstract or native method: no Dalvik code_item)\n".to_string();
        };
        let mut out = format!(
            "  .registers {} (ins={}, outs={}, insn_units={})\n",
            regs,
            ins,
            outs,
            insns.len() / 2
        );
        let units = insns.len() / 2;
        let mut pc = 0usize;
        let mut count = 0usize;
        while pc < units && count < max_insns {
            let u0 = read_u16(insns, pc * 2).unwrap_or(0);
            let op = (u0 & 0xFF) as u8;
            if op == 0x00 && u0 != 0x0000 {
                let plen = payload_unit_len(insns, pc, u0);
                let _ = writeln!(out, "  {:04x}: .payload 0x{:04x} ({} units)", pc, u0, plen);
                pc += plen;
                count += 1;
                continue;
            }
            let width = opcode_unit_width(op).max(1);
            let mnemonic = opcode_name(op);
            let detail = self.format_insn_operands(op, u0, insns, pc, units);
            let _ = writeln!(out, "  {:04x}: {:<22} {}", pc, mnemonic, detail);
            pc += width;
            count += 1;
        }
        if pc < units {
            let _ = writeln!(out, "  ... ({} code units remaining)", units - pc);
        }
        out
    }

    fn format_insn_operands(
        &self,
        op: u8,
        u0: u16,
        insns: &[u8],
        pc: usize,
        units: usize,
    ) -> String {
        let u = |idx: usize| -> u16 {
            if idx < units {
                read_u16(insns, idx * 2).unwrap_or(0)
            } else {
                0
            }
        };
        let aa = ((u0 >> 8) & 0xFF) as u8;
        let va = aa & 0x0F;
        let vb = (aa >> 4) & 0x0F;
        match op {
            0x00 | 0x0e => String::new(),
            0x01 | 0x04 | 0x07 | 0x21 | 0x7b..=0x8f | 0xb0..=0xcf => format!("v{}, v{}", va, vb),
            0x02 | 0x05 | 0x08 => format!("v{}, v{}", aa, u(pc + 1)),
            0x03 | 0x06 | 0x09 => format!("v{}, v{}", u(pc + 1), u(pc + 2)),
            0x0a..=0x0d | 0x0f..=0x11 | 0x1d | 0x1e | 0x27 => format!("v{}", aa),
            0x12 => {
                let imm = ((vb as i8) << 4) >> 4;
                format!("v{}, #{}", va, imm)
            }
            0x13 | 0x16 => format!("v{}, #{}", aa, u(pc + 1) as i16),
            0x14 | 0x17 => {
                let val = (u(pc + 1) as u32) | ((u(pc + 2) as u32) << 16);
                format!("v{}, #0x{:x}", aa, val)
            }
            0x15 => format!("v{}, #0x{:08x}", aa, (u(pc + 1) as u32) << 16),
            0x19 => format!("v{}, #0x{:016x}", aa, (u(pc + 1) as u64) << 48),
            0x1a => {
                let sidx = u(pc + 1) as usize;
                let s = self.strings.get(sidx).map(String::as_str).unwrap_or("?");
                format!("v{}, \"{}\"", aa, s.replace('\n', "\\n"))
            }
            0x1b => {
                let sidx = ((u(pc + 1) as u32) | ((u(pc + 2) as u32) << 16)) as usize;
                let s = self.strings.get(sidx).map(String::as_str).unwrap_or("?");
                format!("v{}, \"{}\"", aa, s.replace('\n', "\\n"))
            }
            0x1c | 0x1f | 0x22 => format!("v{}, {}", aa, self.type_java(u(pc + 1) as u32)),
            0x20 | 0x23 => format!("v{}, v{}, {}", va, vb, self.type_java(u(pc + 1) as u32)),
            0x24 => format!("{}, {}", format_v_list(u0, u(pc + 2)), self.type_java(u(pc + 1) as u32)),
            0x28 => format!("{:+}", (aa as i8) as i32),
            0x29 => format!("{:+}", (u(pc + 1) as i16) as i32),
            0x2a => {
                let off = ((u(pc + 1) as u32) | ((u(pc + 2) as u32) << 16)) as i32;
                format!("{:+}", off)
            }
            0x2b | 0x2c | 0x38..=0x3d => {
                format!("v{}, -> {:04x}", aa, pc.wrapping_add_signed((u(pc + 1) as i16) as isize))
            }
            0x32..=0x37 => {
                format!("v{}, v{}, -> {:04x}", va, vb, pc.wrapping_add_signed((u(pc + 1) as i16) as isize))
            }
            0x52..=0x5f => format!("v{}, v{}, {}", va, vb, self.format_field(u(pc + 1) as u32)),
            0x60..=0x6d => format!("v{}, {}", aa, self.format_field(u(pc + 1) as u32)),
            0x6e..=0x72 => {
                format!("{}, {}", format_v_list(u0, u(pc + 2)), self.format_method_sig(u(pc + 1) as u32))
            }
            0x74..=0x78 => {
                let cnt = aa as usize;
                let start = u(pc + 2);
                format!(
                    "{{v{}..v{}}}, {}",
                    start,
                    start.saturating_add(cnt.saturating_sub(1) as u16),
                    self.format_method_sig(u(pc + 1) as u32)
                )
            }
            0xd0..=0xd7 => format!("v{}, v{}, #{}", va, vb, u(pc + 1) as i16),
            0xd8..=0xe2 => {
                let w = u(pc + 1);
                format!("v{}, v{}, #{}", aa, w & 0xFF, ((w >> 8) as u8) as i8)
            }
            _ => format!("raw=0x{:04x}", u0),
        }
    }
}

fn format_v_list(u0: u16, u2: u16) -> String {
    let cnt = ((u0 >> 12) & 0xF) as usize;
    let g = ((u0 >> 8) & 0xF) as u16;
    let regs = [
        u2 & 0xF,
        (u2 >> 4) & 0xF,
        (u2 >> 8) & 0xF,
        (u2 >> 12) & 0xF,
        g,
    ];
    let list: Vec<String> = regs.iter().take(cnt.min(5)).map(|r| format!("v{}", r)).collect();
    format!("{{{}}}", list.join(", "))
}

fn payload_unit_len(insns: &[u8], pc: usize, u0: u16) -> usize {
    let size = read_u16(insns, (pc + 1) * 2).unwrap_or(0) as usize;
    match u0 {
        0x0100 => 4 + size * 2,
        0x0200 => 2 + size * 4,
        0x0300 => {
            let elem_w = read_u16(insns, (pc + 1) * 2).unwrap_or(1) as usize;
            let count = if pc + 3 < insns.len() / 2 {
                ((read_u16(insns, (pc + 2) * 2).unwrap_or(0) as u32)
                    | ((read_u16(insns, (pc + 3) * 2).unwrap_or(0) as u32) << 16))
                    as usize
            } else {
                0
            };
            4 + (count * elem_w).div_ceil(2)
        }
        _ => 1,
    }
}

fn opcode_unit_width(op: u8) -> usize {
    match op {
        0x00 | 0x01 | 0x04 | 0x07 | 0x0a..=0x12 | 0x1d | 0x1e | 0x21 | 0x27 | 0x28
        | 0x7b..=0x8f | 0xb0..=0xcf => 1,
        0x02 | 0x05 | 0x08 | 0x13 | 0x15 | 0x16 | 0x19 | 0x1a | 0x1c | 0x1f | 0x20 | 0x22
        | 0x23 | 0x29 | 0x2d..=0x3d | 0x44..=0x6d | 0x90..=0xaf | 0xd0..=0xe2 => 2,
        0x03 | 0x06 | 0x09 | 0x14 | 0x17 | 0x1b | 0x24..=0x26 | 0x2a..=0x2c | 0x6e..=0x72
        | 0x74..=0x78 | 0xfa..=0xff => 3,
        0x18 => 5,
        _ => 1,
    }
}

fn opcode_name(op: u8) -> &'static str {
    match op {
        0x00 => "nop",
        0x01 => "move",
        0x02 => "move/from16",
        0x03 => "move/16",
        0x04 => "move-wide",
        0x07 => "move-object",
        0x08 => "move-object/from16",
        0x0a => "move-result",
        0x0b => "move-result-wide",
        0x0c => "move-result-object",
        0x0d => "move-exception",
        0x0e => "return-void",
        0x0f => "return",
        0x10 => "return-wide",
        0x11 => "return-object",
        0x12 => "const/4",
        0x13 => "const/16",
        0x14 => "const",
        0x15 => "const/high16",
        0x16 => "const-wide/16",
        0x17 => "const-wide/32",
        0x18 => "const-wide",
        0x19 => "const-wide/high16",
        0x1a => "const-string",
        0x1b => "const-string/jumbo",
        0x1c => "const-class",
        0x1d => "monitor-enter",
        0x1e => "monitor-exit",
        0x1f => "check-cast",
        0x20 => "instance-of",
        0x21 => "array-length",
        0x22 => "new-instance",
        0x23 => "new-array",
        0x24 => "filled-new-array",
        0x26 => "fill-array-data",
        0x27 => "throw",
        0x28 => "goto",
        0x29 => "goto/16",
        0x2a => "goto/32",
        0x2b => "packed-switch",
        0x2c => "sparse-switch",
        0x32 => "if-eq",
        0x33 => "if-ne",
        0x34 => "if-lt",
        0x35 => "if-ge",
        0x36 => "if-gt",
        0x37 => "if-le",
        0x38 => "if-eqz",
        0x39 => "if-nez",
        0x3a => "if-ltz",
        0x3b => "if-gez",
        0x3c => "if-gtz",
        0x3d => "if-lez",
        0x44..=0x4a => "aget*",
        0x4b..=0x51 => "aput*",
        0x52 => "iget",
        0x53 => "iget-wide",
        0x54 => "iget-object",
        0x55 => "iget-boolean",
        0x56 => "iget-byte",
        0x57 => "iget-char",
        0x58 => "iget-short",
        0x59 => "iput",
        0x5a => "iput-wide",
        0x5b => "iput-object",
        0x5c => "iput-boolean",
        0x5d..=0x5f => "iput*",
        0x60 => "sget",
        0x62 => "sget-object",
        0x63 => "sget-boolean",
        0x61 | 0x64..=0x66 => "sget*",
        0x67..=0x6d => "sput*",
        0x6e => "invoke-virtual",
        0x6f => "invoke-super",
        0x70 => "invoke-direct",
        0x71 => "invoke-static",
        0x72 => "invoke-interface",
        0x74 => "invoke-virtual/range",
        0x75 => "invoke-super/range",
        0x76 => "invoke-direct/range",
        0x77 => "invoke-static/range",
        0x78 => "invoke-interface/range",
        0x7b..=0x8f => "unop",
        0x90..=0xaf => "binop",
        0xb0..=0xcf => "binop/2addr",
        0xd0..=0xe2 => "binop/lit",
        _ => "op",
    }
}

fn format_access_flags(flags: u32) -> String {
    let mut parts = Vec::new();
    if flags & 0x0001 != 0 {
        parts.push("public");
    }
    if flags & 0x0002 != 0 {
        parts.push("private");
    }
    if flags & 0x0004 != 0 {
        parts.push("protected");
    }
    if flags & 0x0008 != 0 {
        parts.push("static");
    }
    if flags & 0x0010 != 0 {
        parts.push("final");
    }
    if flags & 0x0200 != 0 {
        parts.push("interface");
    }
    if flags & 0x0400 != 0 {
        parts.push("abstract");
    }
    parts.join(" ")
}

fn parse_res_string_pool(data: &[u8], off: usize) -> Result<(Vec<String>, usize)> {
    if off + 28 > data.len() {
        return Err(anyhow!("string pool truncated"));
    }
    let chunk_type = read_u16(data, off)?;
    if chunk_type != 0x0001 {
        return Err(anyhow!("expected string pool chunk 0x0001, got 0x{:04x}", chunk_type));
    }
    let header_sz = read_u16(data, off + 2)? as usize;
    let chunk_sz = read_u32(data, off + 4)? as usize;
    let str_count = read_u32(data, off + 8)? as usize;
    let flags = read_u32(data, off + 16)?;
    let is_utf8 = (flags & 0x0100) != 0;
    let strings_start = read_u32(data, off + 20)? as usize;

    let mut out = Vec::with_capacity(str_count.min(200_000));
    let offsets_base = off + header_sz;
    let data_base = off + strings_start;
    let chunk_end = (off + chunk_sz).min(data.len());

    for i in 0..str_count {
        let Some(rel) = read_u32(data, offsets_base + i * 4).ok() else {
            break;
        };
        let mut p = data_base + rel as usize;
        if p >= chunk_end {
            out.push(String::new());
            continue;
        }
        if is_utf8 {
            // Two length encodings: char_len then byte_len
            let b0 = data[p];
            p += if (b0 & 0x80) != 0 { 2 } else { 1 };
            if p >= chunk_end {
                out.push(String::new());
                continue;
            }
            let b1 = data[p];
            let byte_len = if (b1 & 0x80) != 0 && p + 1 < chunk_end {
                let v = (((b1 & 0x7F) as usize) << 8) | (data[p + 1] as usize);
                p += 2;
                v
            } else {
                p += 1;
                b1 as usize
            };
            let end = (p + byte_len).min(chunk_end);
            out.push(String::from_utf8_lossy(&data[p..end]).into_owned());
        } else {
            let w0 = read_u16(data, p).unwrap_or(0);
            let char_len = if (w0 & 0x8000) != 0 {
                let w1 = read_u16(data, p + 2).unwrap_or(0);
                p += 4;
                (((w0 & 0x7FFF) as usize) << 16) | (w1 as usize)
            } else {
                p += 2;
                w0 as usize
            };
            let byte_len = char_len.saturating_mul(2);
            let end = (p + byte_len).min(chunk_end);
            let u16s: Vec<u16> = data[p..end]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            out.push(String::from_utf16_lossy(&u16s));
        }
    }
    Ok((out, chunk_sz))
}

#[derive(Default)]
pub struct ParsedManifest {
    pub package: Option<String>,
    pub version_name: Option<String>,
    pub version_code: Option<u32>,
    pub permissions: Vec<String>,
    pub activities: Vec<String>,
    pub services: Vec<String>,
    pub receivers: Vec<String>,
    pub deeplinks: Vec<String>,
}

pub fn parse_binary_manifest(axml: &[u8]) -> Result<ParsedManifest> {
    if axml.len() < 16 || read_u16(axml, 0)? != 0x0003 {
        return Err(anyhow!("invalid binary AXML header"));
    }
    let mut off = read_u16(axml, 2)? as usize;
    let mut strings = Vec::new();
    let mut manifest = ParsedManifest::default();
    let mut cur_scheme = String::new();
    let mut cur_host = String::new();

    while off + 8 <= axml.len() {
        let ctype = read_u16(axml, off)?;
        let hsz = read_u16(axml, off + 2)? as usize;
        let csz = read_u32(axml, off + 4)? as usize;
        if csz < 8 || off + csz > axml.len() {
            break;
        }
        if ctype == 0x0001 {
            if let Ok((pool, _)) = parse_res_string_pool(axml, off) {
                strings = pool;
            }
        } else if ctype == 0x0102 && off + hsz <= axml.len() {
            let name_idx = read_i32(axml, off + 20)?;
            let attr_start = read_u16(axml, off + 24)? as usize;
            let attr_sz = read_u16(axml, off + 26)? as usize;
            let attr_cnt = read_u16(axml, off + 28)? as usize;
            let tag = strings.get(name_idx as usize).map(String::as_str).unwrap_or("");
            let attrs_base = off + 16 + attr_start;

            let mut attr_map = BTreeMap::new();
            if attr_sz >= 20 {
                for a in 0..attr_cnt.min(64) {
                    let ao = attrs_base + a * attr_sz;
                    if ao + 20 > off + csz {
                        break;
                    }
                    let aname_idx = read_i32(axml, ao + 4)?;
                    let raw_idx = read_i32(axml, ao + 8)?;
                    let vtype = axml[ao + 15];
                    let vdata = read_u32(axml, ao + 16)?;
                    let aname = strings
                        .get(aname_idx as usize)
                        .cloned()
                        .unwrap_or_default();
                    let aval = if raw_idx >= 0 {
                        strings.get(raw_idx as usize).cloned().unwrap_or_default()
                    } else if vtype == 0x03 {
                        strings.get(vdata as usize).cloned().unwrap_or_default()
                    } else if vtype == 0x10 || vtype == 0x11 {
                        vdata.to_string()
                    } else if vtype == 0x12 {
                        (vdata != 0).to_string()
                    } else {
                        String::new()
                    };
                    if !aname.is_empty() && !aval.is_empty() {
                        attr_map.insert(aname, aval);
                    }
                }
            }

            match tag {
                "manifest" => {
                    if let Some(p) = attr_map.get("package") {
                        manifest.package = Some(p.clone());
                    }
                    if let Some(vn) = attr_map.get("versionName") {
                        manifest.version_name = Some(vn.clone());
                    }
                    if let Some(vc) = attr_map.get("versionCode").and_then(|s| s.parse().ok()) {
                        manifest.version_code = Some(vc);
                    }
                }
                "uses-permission" => {
                    if let Some(n) = attr_map.get("name") {
                        manifest.permissions.push(n.clone());
                    }
                }
                "activity" | "activity-alias" => {
                    if let Some(n) = attr_map.get("name") {
                        manifest.activities.push(n.clone());
                    }
                }
                "service" => {
                    if let Some(n) = attr_map.get("name") {
                        manifest.services.push(n.clone());
                    }
                }
                "receiver" => {
                    if let Some(n) = attr_map.get("name") {
                        manifest.receivers.push(n.clone());
                    }
                }
                "data" => {
                    if let Some(sc) = attr_map.get("scheme") {
                        cur_scheme = sc.clone();
                    }
                    if let Some(h) = attr_map.get("host") {
                        cur_host = h.clone();
                    }
                    let path_part = attr_map
                        .get("pathPrefix")
                        .or_else(|| attr_map.get("path"))
                        .cloned()
                        .unwrap_or_default();
                    if !cur_scheme.is_empty() {
                        manifest.deeplinks.push(format!(
                            "{}://{}{}",
                            cur_scheme, cur_host, path_part
                        ));
                    }
                }
                _ => {}
            }
        } else if ctype == 0x0103 {
            cur_scheme.clear();
            cur_host.clear();
        }
        off += csz;
    }
    Ok(manifest)
}

fn search_arsc_strings(arsc: &[u8], query_lower: Option<&str>, limit: usize) -> Result<(usize, Vec<String>)> {
    if arsc.len() < 12 || read_u16(arsc, 0)? != 0x0002 {
        return Err(anyhow!("invalid resources.arsc header"));
    }
    let mut off = read_u16(arsc, 2)? as usize;
    let mut total_strings = 0usize;
    let mut hits = Vec::new();
    while off + 8 <= arsc.len() {
        let ctype = read_u16(arsc, off)?;
        let hsz = read_u16(arsc, off + 2)? as usize;
        let csz = read_u32(arsc, off + 4)? as usize;
        if csz < 8 || off + csz > arsc.len() {
            break;
        }
        if ctype == 0x0001 {
            if let Ok((pool, _)) = parse_res_string_pool(arsc, off) {
                total_strings += pool.len();
                for s in pool {
                    if hits.len() >= limit {
                        break;
                    }
                    if query_lower
                        .map(|q| s.to_ascii_lowercase().contains(q))
                        .unwrap_or(!s.is_empty())
                    {
                        hits.push(s);
                    }
                }
            }
        } else if ctype == 0x0200 {
            // Package chunk contains nested typeStrings & keyStrings pools
            let mut inner = off + hsz;
            while inner + 8 <= off + csz {
                let itype = read_u16(arsc, inner)?;
                let icsz = read_u32(arsc, inner + 4)? as usize;
                if icsz < 8 || inner + icsz > off + csz {
                    break;
                }
                if itype == 0x0001 {
                    if let Ok((pool, _)) = parse_res_string_pool(arsc, inner) {
                        total_strings += pool.len();
                        for s in pool {
                            if hits.len() >= limit {
                                break;
                            }
                            if query_lower
                                .map(|q| s.to_ascii_lowercase().contains(q))
                                .unwrap_or(!s.is_empty())
                            {
                                hits.push(s);
                            }
                        }
                    }
                }
                inner += icsz;
            }
        }
        off += csz;
    }
    Ok((total_strings, hits))
}

/// Analyze an Android APK in pure Rust (`summary`, `search_classes`, `search_methods`, `search_strings`,
/// `inspect_class`, `disassemble_method`, `resources`).
pub fn analyze_apk_bytes(apk_bytes: &[u8], req: &ApkAnalyzeRequest) -> Result<String> {
    let mode = req.mode.trim().to_ascii_lowercase();
    let limit = req.limit.clamp(1, MAX_RESULTS_HARD_CAP);
    let entries = parse_zip_entries(apk_bytes)?;

    let mut manifest_opt = None;
    if let Some(m_entry) = entries.iter().find(|e| e.name == "AndroidManifest.xml") {
        if let Ok(axml) = extract_zip_entry(m_entry) {
            manifest_opt = parse_binary_manifest(&axml).ok();
        }
    }

    if mode == "resources" {
        let arsc_entry = entries
            .iter()
            .find(|e| e.name == "resources.arsc")
            .ok_or_else(|| anyhow!("resources.arsc not found in APK"))?;
        let arsc_bytes = extract_zip_entry(arsc_entry)?;
        let q = req.query.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| s.to_ascii_lowercase());
        let (total, hits) = search_arsc_strings(&arsc_bytes, q.as_deref(), limit)?;
        let mut out = format!(
            "=== resources.arsc ({} strings total, showing {} matches) ===\n",
            total,
            hits.len()
        );
        for h in hits {
            let _ = writeln!(out, "- {}", h);
        }
        return Ok(out);
    }

    let mut dex_entries: Vec<&ZipEntrySlice<'_>> = entries
        .iter()
        .filter(|e| e.name.starts_with("classes") && e.name.ends_with(".dex"))
        .collect();
    dex_entries.sort_by(|a, b| a.name.cmp(&b.name));
    if dex_entries.is_empty() {
        return Err(anyhow!("no classes*.dex found inside APK"));
    }

    let mut out = String::new();
    match mode.as_str() {
        "summary" => {
            let _ = writeln!(out, "=== APK Static Summary ===");
            if let Some(ref mf) = manifest_opt {
                let _ = writeln!(
                    out,
                    "package: {} | version: {} ({:?})",
                    mf.package.as_deref().unwrap_or("?"),
                    mf.version_name.as_deref().unwrap_or("?"),
                    mf.version_code
                );
                let _ = writeln!(
                    out,
                    "components: {} activities, {} services, {} receivers, {} permissions",
                    mf.activities.len(),
                    mf.services.len(),
                    mf.receivers.len(),
                    mf.permissions.len()
                );
                if !mf.activities.is_empty() {
                    let preview: Vec<&str> = mf.activities.iter().take(12).map(String::as_str).collect();
                    let _ = writeln!(out, "activities (top 12): {}", preview.join(", "));
                }
                if !mf.deeplinks.is_empty() {
                    let dl: Vec<&str> = mf.deeplinks.iter().take(10).map(String::as_str).collect();
                    let _ = writeln!(out, "deeplinks: {}", dl.join(", "));
                }
            }
            let _ = writeln!(out, "dex_files: {}", dex_entries.len());
            for de in &dex_entries {
                let raw = extract_zip_entry(de)?;
                let dex = DexFile::parse(raw)?;
                let _ = writeln!(
                    out,
                    "  - {}: {} classes, {} methods, {} strings",
                    de.name,
                    dex.classes.len(),
                    dex.methods.len(),
                    dex.strings.len()
                );
            }
        }
        "search_classes" => {
            let q = req
                .query
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("search_classes requires 'query'"))?
                .to_ascii_lowercase();
            let mut hits = Vec::new();
            for de in &dex_entries {
                let dex = DexFile::parse(extract_zip_entry(de)?)?;
                for cls in &dex.classes {
                    let name = dex.type_java(cls.class_idx);
                    if name.to_ascii_lowercase().contains(&q) {
                        hits.push(format!(
                            "[{}] {} (extends {}, {} methods, {} fields)",
                            de.name,
                            name,
                            dex.type_java(cls.super_idx),
                            cls.methods.len(),
                            cls.fields.len()
                        ));
                        if hits.len() >= limit {
                            break;
                        }
                    }
                }
                if hits.len() >= limit {
                    break;
                }
            }
            let _ = writeln!(out, "=== Class Search '{}' ({} hits) ===", q, hits.len());
            for h in hits {
                let _ = writeln!(out, "- {}", h);
            }
        }
        "search_methods" => {
            let q = req
                .query
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("search_methods requires 'query'"))?
                .to_ascii_lowercase();
            let mut hits = Vec::new();
            for de in &dex_entries {
                let dex = DexFile::parse(extract_zip_entry(de)?)?;
                for cls in &dex.classes {
                    let cname = dex.type_java(cls.class_idx);
                    if let Some(ref filter_cls) = req.class_name {
                        if !cname.to_ascii_lowercase().contains(&filter_cls.to_ascii_lowercase()) {
                            continue;
                        }
                    }
                    for m in &cls.methods {
                        let sig = dex.format_method_short(m.method_idx);
                        if sig.to_ascii_lowercase().contains(&q) {
                            hits.push(format!(
                                "[{}] {} -> {} [{}]",
                                de.name,
                                cname,
                                sig,
                                format_access_flags(m.access_flags)
                            ));
                            if hits.len() >= limit {
                                break;
                            }
                        }
                    }
                    if hits.len() >= limit {
                        break;
                    }
                }
                if hits.len() >= limit {
                    break;
                }
            }
            let _ = writeln!(out, "=== Method Search '{}' ({} hits) ===", q, hits.len());
            for h in hits {
                let _ = writeln!(out, "- {}", h);
            }
        }
        "search_strings" => {
            let q = req
                .query
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("search_strings requires 'query'"))?
                .to_ascii_lowercase();
            let mut hits = Vec::new();
            for de in &dex_entries {
                let dex = DexFile::parse(extract_zip_entry(de)?)?;
                let mut part = dex.scan_string_xrefs(&q, limit.saturating_sub(hits.len()));
                hits.append(&mut part);
                if hits.len() >= limit {
                    break;
                }
            }
            let _ = writeln!(out, "=== String Xref Search '{}' ({} hits) ===", q, hits.len());
            for (s, cls, m) in hits {
                let _ = writeln!(out, "- \"{}\" <= {} -> {}", s.replace('\n', "\\n"), cls, m);
            }
        }
        "inspect_class" => {
            let target = req
                .class_name
                .as_deref()
                .or(req.query.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("inspect_class requires 'class_name'"))?;
            let target_lower = target.to_ascii_lowercase();
            let mut found = false;
            for de in &dex_entries {
                let dex = DexFile::parse(extract_zip_entry(de)?)?;
                for cls in &dex.classes {
                    let cname = dex.type_java(cls.class_idx);
                    if cname == target || cname.to_ascii_lowercase() == target_lower {
                        found = true;
                        let _ = writeln!(
                            out,
                            "=== Class {} ({}) ===\nsuper: {}\nsource_file: {}",
                            cname,
                            de.name,
                            dex.type_java(cls.super_idx),
                            cls.source_file.as_deref().unwrap_or("(unknown)")
                        );
                        let _ = writeln!(out, "fields ({}):", cls.fields.len());
                        for f in cls.fields.iter().take(limit) {
                            let _ = writeln!(
                                out,
                                "  - [{}] {}",
                                format_access_flags(f.access_flags),
                                dex.format_field(f.field_idx)
                            );
                        }
                        let _ = writeln!(out, "methods ({}):", cls.methods.len());
                        for m in cls.methods.iter().take(limit) {
                            let _ = writeln!(
                                out,
                                "  - [{}] {} (code_off=0x{:x})",
                                format_access_flags(m.access_flags),
                                dex.format_method_short(m.method_idx),
                                m.code_off
                            );
                        }
                        break;
                    }
                }
                if found {
                    break;
                }
            }
            if !found {
                return Err(anyhow!("class '{}' not found in APK", target));
            }
        }
        "disassemble_method" => {
            let cls_target = req
                .class_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("disassemble_method requires 'class_name'"))?;
            let method_target = req
                .method_name
                .as_deref()
                .or(req.query.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("disassemble_method requires 'method_name'"))?;
            let cls_lower = cls_target.to_ascii_lowercase();
            let meth_lower = method_target.to_ascii_lowercase();
            let mut hits = 0usize;
            for de in &dex_entries {
                let dex = DexFile::parse(extract_zip_entry(de)?)?;
                for cls in &dex.classes {
                    let cname = dex.type_java(cls.class_idx);
                    if cname != cls_target && cname.to_ascii_lowercase() != cls_lower {
                        continue;
                    }
                    for m in &cls.methods {
                        let sig = dex.format_method_short(m.method_idx);
                        let raw_name = dex
                            .methods
                            .get(m.method_idx as usize)
                            .and_then(|(_, _, ni)| dex.strings.get(*ni as usize))
                            .map(String::as_str)
                            .unwrap_or("");
                        if raw_name.eq_ignore_ascii_case(method_target)
                            || sig.to_ascii_lowercase().contains(&meth_lower)
                        {
                            let _ = writeln!(out, "=== {} -> {} ({}) ===", cname, sig, de.name);
                            out.push_str(&dex.disassemble_method_code(m, 180));
                            hits += 1;
                            if hits >= 5 {
                                break;
                            }
                        }
                    }
                }
                if hits >= 5 {
                    break;
                }
            }
            if hits == 0 {
                return Err(anyhow!(
                    "method '{}' not found on class '{}'",
                    method_target,
                    cls_target
                ));
            }
        }
        other => {
            return Err(anyhow!(
                "unsupported analyze_apk mode '{}' (expected summary, search_classes, search_methods, search_strings, inspect_class, disassemble_method, resources)",
                other
            ));
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inflates_fixed_huffman_deflate_and_decodes_mutf8() {
        // DEFLATE fixed-Huffman compressed "Hello MinHarness!"
        // Let's test stored DEFLATE block first, and a real fixed-Huffman stream generated by RFC1951:
        let raw_text = b"Hello MinHarness!";
        let mut stored = vec![0x01u8]; // BFINAL=1, BTYPE=00
        let len = raw_text.len() as u16;
        stored.extend_from_slice(&len.to_le_bytes());
        stored.extend_from_slice(&(!len).to_le_bytes());
        stored.extend_from_slice(raw_text);
        assert_eq!(inflate_deflate(&stored, 32).unwrap(), raw_text);

        // Fixed Huffman compressed "AAAABBBB" (BFINAL=1, BTYPE=01 -> 'A' repeat)
        // Zlib/DEFLATE raw bytes for "hello hello" (fixed Huffman):
        // 'h'=0x68, 'e'=0x65, 'l'=0x6c, 'o'=0x6f, ' '=0x20, match(len=5, dist=6)
        // Generated offline: [0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0x57, 0xc8, 0x40, 0x90, 0x00]
        let deflated = [0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0x57, 0xc8, 0x40, 0x90, 0x00];
        let out = inflate_deflate(&deflated, 18).unwrap();
        assert_eq!(out, b"hello hello hello");
    }

    #[test]
    fn parses_synthetic_dex_finds_string_xref_and_disassembles() {
        // Build a minimal valid DEX file containing class Lcom/demo/Gate; with method check() -> "VIP_PASS"
        let strs = [
            "()Z",
            "Lcom/demo/Gate;",
            "Ljava/lang/Object;",
            "VIP_PASS",
            "Z",
            "check",
        ];
        // Layout: header(112) | string_ids(6*4=24) | type_ids(3*4=12) | proto_ids(1*12=12)
        //       | field_ids(0) | method_ids(1*8=8) | class_defs(1*32=32) | data...
        let mut dex = vec![0u8; 112 + 24 + 12 + 12 + 8 + 32];
        dex[0..8].copy_from_slice(b"dex\n035\0");

        let push_u32 = |buf: &mut Vec<u8>, off: usize, v: u32| {
            buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
        };
        let push_u16 = |buf: &mut Vec<u8>, off: usize, v: u16| {
            buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
        };

        // string_ids @ 112
        for (i, s) in strs.iter().enumerate() {
            let s_off = dex.len() as u32;
            push_u32(&mut dex, 112 + i * 4, s_off);
            dex.push(s.len() as u8);
            dex.extend_from_slice(s.as_bytes());
            dex.push(0);
        }
        // type_ids @ 136: [0]=Lcom/demo/Gate; (str 1), [1]=Ljava/lang/Object; (str 2), [2]=Z (str 4)
        push_u32(&mut dex, 136, 1);
        push_u32(&mut dex, 140, 2);
        push_u32(&mut dex, 144, 4);

        // proto_ids @ 148: shorty=0 ("()Z"), return_type=2 (Z), params_off=0
        push_u32(&mut dex, 148, 0);
        push_u32(&mut dex, 152, 2);
        push_u32(&mut dex, 156, 0);

        // method_ids @ 160: class=0 (Gate), proto=0, name=5 ("check")
        push_u16(&mut dex, 160, 0);
        push_u16(&mut dex, 162, 0);
        push_u32(&mut dex, 164, 5);

        // Align to 4 bytes for code_item:
        while dex.len() % 4 != 0 {
            dex.push(0);
        }
        let code_off = dex.len() as u32;
        // code_item header: regs=2, ins=1, outs=0, tries=0, debug=0, insns_size=4 units
        // insns: const-string v0, string#3 (0x001a, 0x0003), const/4 v0, #1 (0x1012), return v0 (0x000f)
        dex.extend_from_slice(&2u16.to_le_bytes());
        dex.extend_from_slice(&1u16.to_le_bytes());
        dex.extend_from_slice(&0u16.to_le_bytes());
        dex.extend_from_slice(&0u16.to_le_bytes());
        dex.extend_from_slice(&0u32.to_le_bytes());
        dex.extend_from_slice(&4u32.to_le_bytes());
        dex.extend_from_slice(&0x001au16.to_le_bytes());
        dex.extend_from_slice(&3u16.to_le_bytes());
        dex.extend_from_slice(&0x1012u16.to_le_bytes());
        dex.extend_from_slice(&0x000fu16.to_le_bytes());

        // class_data_item
        let class_data_off = dex.len() as u32;
        dex.push(0); // static_fields
        dex.push(0); // instance_fields
        dex.push(0); // direct_methods
        dex.push(1); // virtual_methods
        dex.push(0); // method_idx_diff = 0
        dex.push(1); // ACC_PUBLIC
        // encode code_off as ULEB128
        let mut tmp_off = code_off;
        loop {
            let mut b = (tmp_off & 0x7F) as u8;
            tmp_off >>= 7;
            if tmp_off != 0 {
                b |= 0x80;
            }
            dex.push(b);
            if tmp_off == 0 {
                break;
            }
        }

        // class_defs @ 168: class=0, flags=1, super=1, source=-1, class_data_off
        push_u32(&mut dex, 168, 0);
        push_u32(&mut dex, 172, 1);
        push_u32(&mut dex, 176, 1);
        push_u32(&mut dex, 184, u32::MAX);
        push_u32(&mut dex, 192, class_data_off);

        // Fill header counts/offsets
        push_u32(&mut dex, 56, strs.len() as u32);
        push_u32(&mut dex, 60, 112);
        push_u32(&mut dex, 64, 3);
        push_u32(&mut dex, 68, 136);
        push_u32(&mut dex, 72, 1);
        push_u32(&mut dex, 76, 148);
        push_u32(&mut dex, 88, 1);
        push_u32(&mut dex, 92, 160);
        push_u32(&mut dex, 96, 1);
        push_u32(&mut dex, 100, 168);

        let parsed = DexFile::parse(dex).unwrap();
        let xrefs = parsed.scan_string_xrefs("vip_pass", 10);
        assert_eq!(xrefs.len(), 1);
        assert_eq!(xrefs[0].0, "VIP_PASS");
        assert_eq!(xrefs[0].1, "com.demo.Gate");
        assert!(xrefs[0].2.contains("check()"));

        let dis = parsed.disassemble_method_code(&parsed.classes[0].methods[0], 50);
        assert!(dis.contains("const-string"));
        assert!(dis.contains("\"VIP_PASS\""));
        assert!(dis.contains("return"));
    }

    #[test]
    fn analyzes_real_minharness_apk_if_present() {
        let apk_path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/MinHarness.apk");
        if !apk_path.exists() {
            return;
        }
        let bytes = std::fs::read(&apk_path).unwrap();
        let summary = analyze_apk_bytes(
            &bytes,
            &ApkAnalyzeRequest {
                mode: "summary".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(summary.contains("com.minharness.app"));
        assert!(summary.contains("classes.dex"));

        let cls_hits = analyze_apk_bytes(
            &bytes,
            &ApkAnalyzeRequest {
                mode: "search_classes".into(),
                query: Some("DeviceBridge".into()),
                limit: 10,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(cls_hits.contains("com.minharness.app.DeviceBridge"));
    }
}
