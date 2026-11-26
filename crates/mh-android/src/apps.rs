use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppEntry {
    pub package: String,
    pub label: String,
    #[serde(default)]
    pub launcher_activity: Option<String>,
}

/// Common Chinese & Android system app aliases mapped to candidate package names.
/// Used as a fast fallback when dynamic PackageManager label index is unavailable.
const APP_ALIASES: &[(&[&str], &[&str])] = &[
    (&["设置", "系统设置", "settings"], &["com.android.settings"]),
    (&["微信", "wechat", "weixin"], &["com.tencent.mm"]),
    (&["支付宝", "alipay"], &["com.eg.android.AlipayGphone"]),
    (&["美团", "meituan"], &["com.sankuai.meituan"]),
    (&["美团外卖"], &["com.sankuai.meituan.takeoutnew", "com.sankuai.meituan"]),
    (&["饿了么", "eleme"], &["me.ele"]),
    (&["淘宝", "taobao"], &["com.taobao.taobao"]),
    (&["天猫", "tmall"], &["com.tmall.wireless"]),
    (&["京东", "jd"], &["com.jingdong.app.mall"]),
    (&["拼多多", "pdd"], &["com.xunmeng.pinduoduo"]),
    (&["闲鱼", "xianyu"], &["com.taobao.idlefish"]),
    (&["抖音", "douyin"], &["com.ss.android.ugc.aweme"]),
    (&["快手", "kuaishou"], &["com.smile.gifmaker"]),
    (&["小红书", "red", "xhs"], &["com.xingin.xhs"]),
    (&["哔哩哔哩", "b站", "bilibili"], &["tv.danmaku.bili"]),
    (&["高德地图", "高德", "amap"], &["com.autonavi.minimap"]),
    (&["百度地图", "baidumap"], &["com.baidu.BaiduMap"]),
    (&["滴滴", "滴滴出行", "didi"], &["com.sdu.didi.psnger"]),
    (&["网易云音乐", "网易云"], &["com.netease.cloudmusic"]),
    (&["qq音乐"], &["com.tencent.qqmusic"]),
    (&["酷狗音乐", "酷狗"], &["com.kugou.android"]),
    (&["qq"], &["com.tencent.mobileqq"]),
    (&["微博", "weibo"], &["com.sina.weibo"]),
    (&["知乎", "zhihu"], &["com.zhihu.android"]),
    (&["飞书", "feishu", "lark"], &["com.ss.android.lark"]),
    (&["钉钉", "dingtalk"], &["com.alibaba.android.rimet"]),
    (&["企业微信", "wecom"], &["com.tencent.wework"]),
    (&["携程", "ctrip"], &["ctrip.android.view"]),
    (&["12306", "铁路12306"], &["com.MobileTicket"]),
    (&["剪映", "capcut"], &["com.lemon.lv", "com.lemon.lvoverseas"]),
    (&["百度网盘", "网盘"], &["com.baidu.netdisk"]),
    (&["夸克", "quark"], &["com.quark.browser"]),
    (&["百度", "baidu"], &["com.baidu.searchbox"]),
    (&["wps"], &["cn.wps.moffice_eng"]),
    (&["deepseek"], &["com.deepseek.chat"]),
    (&["豆包", "doubao"], &["com.larus.nova"]),
    (&["酷安", "coolapk"], &["com.coolapk.market"]),
    (&["telegram", "tg", "电报"], &["org.telegram.messenger", "org.telegram.messenger.web", "tw.nekomimi.nekogram"]),
    (&["youtube", "油管"], &["com.google.android.youtube"]),
    (&["github"], &["com.github.android"]),
    (&["play商店", "google play", "play store"], &["com.android.vending"]),
    (&["kernelsu", "ksu"], &["me.weishu.kernelsu", "com.rifsxd.ksunext"]),
    (&["apatch"], &["me.bmax.apatch"]),
    (&["magisk"], &["com.topjohnwu.magisk"]),
    (&["termux"], &["com.termux"]),
    (
        &["浏览器", "chrome", "browser"],
        &[
            "com.android.chrome",
            "com.microsoft.emmx",
            "com.quark.browser",
            "com.android.browser",
            "com.heytap.browser",
            "com.vivo.browser",
            "com.sec.android.app.sbrowser",
            "mark.via",
            "org.mozilla.firefox",
        ],
    ),
    (
        &["相机", "camera"],
        &[
            "com.android.camera",
            "com.google.android.GoogleCamera",
            "com.oplus.camera",
            "com.oneplus.camera",
            "com.huawei.camera",
            "com.sec.android.app.camera",
        ],
    ),
    (
        &["相册", "图库", "photos", "gallery"],
        &[
            "com.google.android.apps.photos",
            "com.miui.gallery",
            "com.coloros.gallery3d",
            "com.oneplus.gallery",
            "com.vivo.gallery",
            "com.sec.android.gallery3d",
            "com.android.gallery3d",
        ],
    ),
    (
        &["时钟", "闹钟", "clock"],
        &[
            "com.google.android.deskclock",
            "com.android.deskclock",
            "com.coloros.alarmclock",
            "com.oneplus.deskclock",
            "com.sec.android.app.clockpackage",
        ],
    ),
    (
        &["日历", "calendar"],
        &[
            "com.google.android.calendar",
            "com.android.calendar",
            "com.xiaomi.calendar",
            "com.coloros.calendar",
            "com.samsung.android.calendar",
        ],
    ),
    (
        &["计算器", "calculator"],
        &[
            "com.google.android.calculator",
            "com.miui.calculator",
            "com.coloros.calculator",
            "com.oneplus.calculator",
            "com.android.calculator2",
        ],
    ),
    (
        &["短信", "信息", "messages", "sms"],
        &[
            "com.google.android.apps.messaging",
            "com.android.mms",
            "com.samsung.android.messaging",
        ],
    ),
    (
        &["电话", "拨号", "phone", "dialer"],
        &[
            "com.google.android.dialer",
            "com.android.contacts",
            "com.android.dialer",
            "com.samsung.android.dialer",
        ],
    ),
    (
        &["文件管理", "文件", "files"],
        &[
            "com.google.android.apps.nbu.files",
            "com.android.fileexplorer",
            "com.coloros.filemanager",
            "com.oneplus.filemanager",
            "com.google.android.documentsui",
            "com.android.documentsui",
        ],
    ),
];

/// Resolve a user/LLM app query using dynamic localized labels first, then aliases & package fuzzy match.
pub fn resolve_package_with_labels(
    query: &str,
    labeled_apps: &[AppEntry],
    installed_packages: &[String],
) -> Option<(String, Option<String>)> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    let q_lower = q.to_lowercase();

    // 1. Exact package match in labeled apps (carries exact launcher activity!)
    if let Some(app) = labeled_apps
        .iter()
        .find(|a| a.package.eq_ignore_ascii_case(q))
    {
        return Some((app.package.clone(), app.launcher_activity.clone()));
    }

    // 2. Exact localized label match (e.g. "招商银行", "剪映", "红魔游戏空间")
    if let Some(app) = labeled_apps
        .iter()
        .find(|a| a.label.trim().to_lowercase() == q_lower)
    {
        return Some((app.package.clone(), app.launcher_activity.clone()));
    }

    // 3. Contains match on localized labels (prefer shortest matching label)
    let mut label_hits: Vec<&AppEntry> = labeled_apps
        .iter()
        .filter(|a| {
            let l = a.label.trim().to_lowercase();
            !l.is_empty() && (l.contains(&q_lower) || q_lower.contains(&l))
        })
        .collect();
    label_hits.sort_by_key(|a| a.label.len());
    if let Some(app) = label_hits.first() {
        return Some((app.package.clone(), app.launcher_activity.clone()));
    }

    // 4. Fallback to alias / package name matching
    resolve_package(q, installed_packages).map(|pkg| {
        let act = labeled_apps
            .iter()
            .find(|a| a.package.eq_ignore_ascii_case(&pkg))
            .and_then(|a| a.launcher_activity.clone());
        (pkg, act)
    })
}

/// Resolve a user/LLM app query (e.g. "微信", "设置", "com.android.settings") to an installed package name.
pub fn resolve_package(query: &str, installed_packages: &[String]) -> Option<String> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    let q_lower = q.to_lowercase();

    // 1. Exact package name match
    if let Some(exact) = installed_packages
        .iter()
        .find(|p| p.to_lowercase() == q_lower)
    {
        return Some(exact.clone());
    }

    // 2. Alias lookup against installed packages
    for (aliases, candidates) in APP_ALIASES {
        if aliases
            .iter()
            .any(|a| *a == q_lower || q_lower.contains(a) || a.contains(q_lower.as_str()))
        {
            for cand in *candidates {
                if let Some(found) = installed_packages
                    .iter()
                    .find(|p| p.eq_ignore_ascii_case(cand))
                {
                    return Some(found.clone());
                }
            }
        }
    }

    // 3. Substring fuzzy match on installed package names (prefer shorter package names)
    let mut matches: Vec<&String> = installed_packages
        .iter()
        .filter(|p| p.to_lowercase().contains(&q_lower))
        .collect();
    matches.sort_by_key(|p| p.len());
    matches.first().map(|p| (*p).clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_chinese_and_exact_packages() {
        let installed = vec![
            "com.android.settings".to_string(),
            "com.tencent.mm".to_string(),
            "com.google.android.deskclock".to_string(),
            "me.weishu.kernelsu".to_string(),
        ];
        assert_eq!(
            resolve_package("设置", &installed).as_deref(),
            Some("com.android.settings")
        );
        assert_eq!(
            resolve_package("微信", &installed).as_deref(),
            Some("com.tencent.mm")
        );
        assert_eq!(
            resolve_package("闹钟", &installed).as_deref(),
            Some("com.google.android.deskclock")
        );
        assert_eq!(
            resolve_package("kernelsu", &installed).as_deref(),
            Some("me.weishu.kernelsu")
        );
    }

    #[test]
    fn resolves_dynamic_localized_app_labels() {
        let apps = vec![AppEntry {
            package: "cmb.pb".to_string(),
            label: "招商银行".to_string(),
            launcher_activity: Some("cmb.pb/.app.mainframe.container.PBMainActivity".to_string()),
        }];
        let resolved = resolve_package_with_labels("招商银行", &apps, &[]).unwrap();
        assert_eq!(resolved.0, "cmb.pb");
        assert!(resolved.1.unwrap().contains("PBMainActivity"));
    }
}
