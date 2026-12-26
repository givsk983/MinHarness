use crate::geek::crc32_ieee;
use anyhow::{anyhow, Context, Result};

#[derive(Debug, Clone)]
struct ParsedZipEntry<'a> {
    name: String,
    version_made_by: u16,
    version_needed: u16,
    flags: u16,
    method: u16,
    mod_time: u16,
    mod_date: u16,
    crc32: u32,
    comp_size: u32,
    uncomp_size: u32,
    ext_attr: u32,
    payload: &'a [u8],
}

pub(super) fn read_u16_le(buf: &[u8], off: usize) -> Result<u16> {
    let slice = buf
        .get(off..off + 2)
        .ok_or_else(|| anyhow!("unexpected EOF reading u16 at offset {}", off))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

pub(super) fn read_u32_le(buf: &[u8], off: usize) -> Result<u32> {
    let slice = buf
        .get(off..off + 4)
        .ok_or_else(|| anyhow!("unexpected EOF reading u32 at offset {}", off))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn is_classes_dex_name(name: &str) -> bool {
    if name == "classes.dex" {
        return true;
    }
    if let Some(rest) = name
        .strip_prefix("classes")
        .and_then(|s| s.strip_suffix(".dex"))
    {
        return !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit());
    }
    false
}

/// Pure-Rust APK ZIP merger + zipalign (4-byte alignment for stored entries, 16384-byte page alignment for `.so`).
/// Copies compressed payloads verbatim from `base_apk` (including Data-Descriptor bit-3 entries), strips any stale
/// `classes*.dex`, appends all provided `dex_entries` uncompressed & 4-byte aligned, and writes a clean EOCD.
pub fn merge_apk_with_dex_and_align(
    base_apk: &[u8],
    dex_entries: &[(String, Vec<u8>)],
) -> Result<Vec<u8>> {
    if base_apk.len() < 22 {
        return Err(anyhow!("base APK is too small ({} bytes)", base_apk.len()));
    }

    // Locate EOCD scanning backwards (max 65535 comment + 22 EOCD)
    let min_pos = base_apk.len().saturating_sub(22 + 65_535);
    let mut eocd_pos = None;
    let mut pos = base_apk.len() - 22;
    loop {
        if base_apk.get(pos..pos + 4) == Some(&[0x50, 0x4b, 0x05, 0x06]) {
            let comment_len = read_u16_le(base_apk, pos + 20)? as usize;
            if pos + 22 + comment_len == base_apk.len() {
                eocd_pos = Some(pos);
                break;
            }
        }
        if pos == min_pos {
            break;
        }
        pos -= 1;
    }
    let eocd_pos = eocd_pos.ok_or_else(|| anyhow!("invalid base APK: EOCD signature not found"))?;
    let cd_count = read_u16_le(base_apk, eocd_pos + 10)? as usize;
    let cd_size = read_u32_le(base_apk, eocd_pos + 12)? as usize;
    let cd_offset = read_u32_le(base_apk, eocd_pos + 16)? as usize;

    if cd_offset.saturating_add(cd_size) > eocd_pos {
        return Err(anyhow!("invalid base APK: central directory exceeds EOCD"));
    }

    let mut kept_entries: Vec<ParsedZipEntry<'_>> = Vec::with_capacity(cd_count);
    let mut cursor = cd_offset;
    for _ in 0..cd_count {
        if base_apk.get(cursor..cursor + 4) != Some(&[0x50, 0x4b, 0x01, 0x02]) {
            return Err(anyhow!(
                "invalid base APK: bad central directory header at {}",
                cursor
            ));
        }
        let version_made_by = read_u16_le(base_apk, cursor + 4)?;
        let version_needed = read_u16_le(base_apk, cursor + 6)?;
        let flags = read_u16_le(base_apk, cursor + 8)?;
        let method = read_u16_le(base_apk, cursor + 10)?;
        let mod_time = read_u16_le(base_apk, cursor + 12)?;
        let mod_date = read_u16_le(base_apk, cursor + 14)?;
        let crc32 = read_u32_le(base_apk, cursor + 16)?;
        let comp_size = read_u32_le(base_apk, cursor + 20)?;
        let uncomp_size = read_u32_le(base_apk, cursor + 24)?;
        let name_len = read_u16_le(base_apk, cursor + 28)? as usize;
        let extra_len = read_u16_le(base_apk, cursor + 30)? as usize;
        let comment_len = read_u16_le(base_apk, cursor + 32)? as usize;
        let ext_attr = read_u32_le(base_apk, cursor + 38)?;
        let local_offset = read_u32_le(base_apk, cursor + 42)? as usize;

        let name_end = cursor + 46 + name_len;
        let name_bytes = base_apk
            .get(cursor + 46..name_end)
            .ok_or_else(|| anyhow!("central directory entry name out of bounds"))?;
        let name = String::from_utf8(name_bytes.to_vec())
            .context("base APK contains non-UTF-8 entry name")?;
        cursor = name_end + extra_len + comment_len;

        if is_classes_dex_name(&name) {
            continue;
        }

        if base_apk.get(local_offset..local_offset + 4) != Some(&[0x50, 0x4b, 0x03, 0x04]) {
            return Err(anyhow!(
                "invalid base APK: missing LFH at {} for '{}'",
                local_offset,
                name
            ));
        }
        let lfh_name_len = read_u16_le(base_apk, local_offset + 26)? as usize;
        let lfh_extra_len = read_u16_le(base_apk, local_offset + 28)? as usize;
        let data_start = local_offset + 30 + lfh_name_len + lfh_extra_len;
        let data_end = data_start
            .checked_add(comp_size as usize)
            .ok_or_else(|| anyhow!("entry payload size overflow for '{}'", name))?;
        if data_end > cd_offset {
            return Err(anyhow!(
                "entry '{}' payload ({}..{}) overlaps central directory ({})",
                name,
                data_start,
                data_end,
                cd_offset
            ));
        }

        kept_entries.push(ParsedZipEntry {
            name,
            version_made_by,
            version_needed,
            // Clear bit 3 (Data Descriptor) because we write true crc32/sizes into LFH directly.
            flags: flags & !0x0008,
            method,
            mod_time,
            mod_date,
            crc32,
            comp_size,
            uncomp_size,
            ext_attr,
            payload: &base_apk[data_start..data_end],
        });
    }

    let extra_bytes_est: usize = dex_entries.iter().map(|(_, b)| b.len() + 128).sum();
    let mut out = Vec::with_capacity(base_apk.len() + extra_bytes_est);
    let mut central = Vec::with_capacity((kept_entries.len() + dex_entries.len()) * 96);
    let mut total_count: u16 = 0;

    let write_entry = |out: &mut Vec<u8>,
                       central: &mut Vec<u8>,
                       total_count: &mut u16,
                       name: &str,
                       version_made_by: u16,
                       version_needed: u16,
                       flags: u16,
                       method: u16,
                       mod_time: u16,
                       mod_date: u16,
                       crc32: u32,
                       comp_size: u32,
                       uncomp_size: u32,
                       ext_attr: u32,
                       payload: &[u8]|
     -> Result<()> {
        let name_bytes = name.as_bytes();
        let name_len_u16 = u16::try_from(name_bytes.len())
            .map_err(|_| anyhow!("zip entry name too long: {}", name))?;
        let local_offset =
            u32::try_from(out.len()).map_err(|_| anyhow!("APK exceeds 4GB ZIP32 limit"))?;

        // Zipalign padding for uncompressed STORED entries (16384 for .so native libs, 4 otherwise).
        let pad: usize = if method == 0 && !payload.is_empty() {
            let align = if name.ends_with(".so") { 16384 } else { 4 };
            let data_pos = out.len() + 30 + name_bytes.len();
            (align - (data_pos % align)) % align
        } else {
            0
        };
        let pad_u16 = pad as u16;

        // Local File Header (30 + name_len + pad)
        out.extend_from_slice(&0x04034b50u32.to_le_bytes());
        out.extend_from_slice(&version_needed.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&mod_time.to_le_bytes());
        out.extend_from_slice(&mod_date.to_le_bytes());
        out.extend_from_slice(&crc32.to_le_bytes());
        out.extend_from_slice(&comp_size.to_le_bytes());
        out.extend_from_slice(&uncomp_size.to_le_bytes());
        out.extend_from_slice(&name_len_u16.to_le_bytes());
        out.extend_from_slice(&pad_u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        if pad > 0 {
            out.resize(out.len() + pad, 0u8);
        }
        out.extend_from_slice(payload);

        // Central Directory File Header (46 + name_len)
        central.extend_from_slice(&0x02014b50u32.to_le_bytes());
        central.extend_from_slice(&version_made_by.to_le_bytes());
        central.extend_from_slice(&version_needed.to_le_bytes());
        central.extend_from_slice(&flags.to_le_bytes());
        central.extend_from_slice(&method.to_le_bytes());
        central.extend_from_slice(&mod_time.to_le_bytes());
        central.extend_from_slice(&mod_date.to_le_bytes());
        central.extend_from_slice(&crc32.to_le_bytes());
        central.extend_from_slice(&comp_size.to_le_bytes());
        central.extend_from_slice(&uncomp_size.to_le_bytes());
        central.extend_from_slice(&name_len_u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&ext_attr.to_le_bytes());
        central.extend_from_slice(&local_offset.to_le_bytes());
        central.extend_from_slice(name_bytes);

        *total_count = total_count
            .checked_add(1)
            .ok_or_else(|| anyhow!("APK exceeds 65535 ZIP entries"))?;
        Ok(())
    };

    for entry in kept_entries {
        write_entry(
            &mut out,
            &mut central,
            &mut total_count,
            &entry.name,
            entry.version_made_by,
            entry.version_needed,
            entry.flags,
            entry.method,
            entry.mod_time,
            entry.mod_date,
            entry.crc32,
            entry.comp_size,
            entry.uncomp_size,
            entry.ext_attr,
            entry.payload,
        )?;
    }

    for (dex_name, dex_bytes) in dex_entries {
        let size = u32::try_from(dex_bytes.len())
            .map_err(|_| anyhow!("DEX file '{}' exceeds 4GB", dex_name))?;
        let crc = crc32_ieee(dex_bytes);
        write_entry(
            &mut out,
            &mut central,
            &mut total_count,
            dex_name,
            0x0314,
            20,
            0x0800,
            0, // STORED (uncompressed, 4-byte aligned)
            0,
            0x597A,
            crc,
            size,
            size,
            0o100644 << 16,
            dex_bytes,
        )?;
    }

    let cd_off = u32::try_from(out.len()).map_err(|_| anyhow!("APK exceeds 4GB ZIP32 limit"))?;
    let cd_sz = u32::try_from(central.len()).map_err(|_| anyhow!("CD exceeds 4GB limit"))?;
    out.extend_from_slice(&central);

    // End of Central Directory Record (22 bytes)
    out.extend_from_slice(&0x06054b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&total_count.to_le_bytes());
    out.extend_from_slice(&total_count.to_le_bytes());
    out.extend_from_slice(&cd_sz.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());

    Ok(out)
}
