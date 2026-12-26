use crate::events::HarnessEvent;
use crate::skill_macro::{crystallize_macro_from_events, validate_and_audit_macro, SkillMacro};
use crate::trajectory::TrajectoryStore;
use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use mh_model::{ChatMessage, ModelProvider};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::fs;
use tracing::warn;

fn default_true() -> bool {
    true
}

fn default_version() -> u32 {
    1
}

/// Cultivation maturity stage of a Skill as it accumulates practice runs, lessons, and refinements.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SkillStage {
    /// Lv.1 萌芽: newly authored or bootstrapped draft
    #[default]
    Seed,
    /// Lv.2 成长: tested in practice or refined at least once
    Sprout,
    /// Lv.3 熟练: repeatedly verified with high success rate
    Proficient,
    /// Lv.4 精通: battle-tested and evolved across multiple runs
    Master,
}

impl SkillStage {
    pub fn compute(xp: u32, success_count: u32, version: u32) -> Self {
        if xp >= 180 && success_count >= 6 && version >= 2 {
            Self::Master
        } else if xp >= 75 && success_count >= 2 {
            Self::Proficient
        } else if xp >= 25 || success_count >= 1 || version >= 2 {
            Self::Sprout
        } else {
            Self::Seed
        }
    }

    pub fn level(&self) -> u8 {
        match self {
            Self::Seed => 1,
            Self::Sprout => 2,
            Self::Proficient => 3,
            Self::Master => 4,
        }
    }

    pub fn label_zh(&self) -> &'static str {
        match self {
            Self::Seed => "萌芽 Lv.1",
            Self::Sprout => "成长 Lv.2",
            Self::Proficient => "熟练 Lv.3",
            Self::Master => "精通 Lv.4",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillLesson {
    pub ts: DateTime<Utc>,
    #[serde(default)]
    pub session_id: Option<String>,
    /// "tip" | "pitfall" | "user_feedback"
    #[serde(default = "default_lesson_kind")]
    pub kind: String,
    pub note: String,
}

fn default_lesson_kind() -> String {
    "tip".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillRevision {
    pub version: u32,
    pub ts: DateTime<Utc>,
    pub note: String,
    #[serde(default)]
    pub source_session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillMeta {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub triggers: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub xp: u32,
    #[serde(default)]
    pub stage: SkillStage,
    #[serde(default)]
    pub use_count: u32,
    #[serde(default)]
    pub success_count: u32,
    #[serde(default)]
    pub fail_count: u32,
    #[serde(default)]
    pub lessons: Vec<SkillLesson>,
    #[serde(default)]
    pub revisions: Vec<SkillRevision>,
    #[serde(default)]
    pub source_sessions: Vec<String>,
    #[serde(default)]
    pub has_macro: bool,
    #[serde(default)]
    pub macro_enabled: bool,
    #[serde(default)]
    pub macro_steps: usize,
    #[serde(default)]
    pub macro_replay_count: u32,
    #[serde(default)]
    pub macro_replay_success_count: u32,
    #[serde(default)]
    pub macro_fallback_count: u32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl SkillMeta {
    pub fn recompute_stage(&mut self) {
        self.stage = SkillStage::compute(self.xp, self.success_count, self.version);
    }

    pub fn success_rate_percent(&self) -> u32 {
        if self.use_count == 0 {
            0
        } else {
            ((self.success_count as f64 / self.use_count as f64) * 100.0).round() as u32
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Skill {
    #[serde(flatten)]
    pub meta: SkillMeta,
    pub instructions: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveSkillInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub description: String,
    pub instructions: String,
    #[serde(default)]
    pub triggers: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub change_note: Option<String>,
    #[serde(default)]
    pub source_session_id: Option<String>,
    #[serde(default)]
    pub bonus_xp: u32,
}

/// Persistent Skill repository storing each skill as a standard `SKILL.md` + `meta.json` + version history.
#[derive(Debug, Clone)]
pub struct SkillStore {
    root_dir: PathBuf,
}

impl SkillStore {
    pub fn new(root_dir: impl AsRef<Path>) -> Self {
        Self {
            root_dir: root_dir.as_ref().to_path_buf(),
        }
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    pub fn skill_dir(&self, id: &str) -> PathBuf {
        self.root_dir.join(sanitize_skill_id(id))
    }

    /// Seed starter example skills once on first initialization so users have concrete references immediately.
    pub async fn ensure_seed_skills(&self) -> Result<()> {
        fs::create_dir_all(&self.root_dir).await?;
        let marker = self.root_dir.join(".seeded_v1");
        if marker.exists() {
            return Ok(());
        }
        let existing = self.list_skills().await.unwrap_or_default();
        if existing.is_empty() {
            let seeds = vec![
                SaveSkillInput {
                    id: Some("battery-health-audit".to_string()),
                    name: "内核电池真实寿命体检".to_string(),
                    description: "跨过厂商限制直读内核电量计指标，分析电池真实循环次数、容量衰减、SOH 与温控状态".to_string(),
                    instructions: r#"## 执行步骤
1. 直接调用 `probe_system(scope="battery")`，不要去点厂商自带的“设置 → 电池”界面（厂商 UI 会隐藏真实底层电量计参数）。
2. 解析返回的核心内核节点：
   - `charge_full`（当前真实满充容量）与 `charge_full_design`（出厂设计容量）
   - `cycle_count`（真实循环次数）
   - `qcom-battery/soh` 或 `health`、内阻 `resistance`、当前电压与温度
3. 判断是否为双电芯（2S 串联，电压通常在 7.6V–8.9V 区间）：若是双电芯，向用户明确说明单芯/等效总容量换算关系。
4. 计算真实健康度 `charge_full / charge_full_design * 100%`，结合循环次数和温度给出直观结论与养护建议，然后调用 `done(summary)` 输出结构化中文报告。

## 注意事项
- 优先展示原始内核读数与换算公式，避免凭空估算。"#
                        .to_string(),
                    triggers: vec![
                        "电池寿命".into(),
                        "电池健康".into(),
                        "电量计".into(),
                        "循环次数".into(),
                        "battery".into(),
                    ],
                    tags: vec!["root".into(), "hardware".into(), "diagnostic".into()],
                    enabled: Some(true),
                    change_note: Some("内置示例 Skill".into()),
                    source_session_id: None,
                    bonus_xp: 10,
                },
                SaveSkillInput {
                    id: Some("wechat-unread-digest".to_string()),
                    name: "微信未读消息整理".to_string(),
                    description: "打开微信并扫描聊天列表中的未读消息，安全汇总要点，绝不擅自回复或触发转账".to_string(),
                    instructions: r#"## 执行步骤
1. 调用 `launch_app(query="微信")` 直接拉起微信。
2. 观察首屏界面：如遇到开屏提示、青少年模式弹窗或更新提醒，先点击“我知道了/取消/关闭”。
3. 确认处于底部「微信」消息列表页；扫描含未读红点或数字角标的会话项。
4. 逐个点击需要查看详情的重要未读会话，读取最新聊天内容后按 `BACK` 返回列表；如列表较长，使用 `scroll_element(direction="down")` 翻阅。
5. 汇总所有未读消息的发送者、关键内容与紧急程度，立即调用 `done(summary)` 汇报给用户。

## 安全红线
- 仅阅读与汇总，未经用户明确要求**禁止**发送任何消息或点击红包/转账。"#
                        .to_string(),
                    triggers: vec![
                        "微信".into(),
                        "未读消息".into(),
                        "聊天记录".into(),
                        "com.tencent.mm".into(),
                    ],
                    tags: vec!["gui".into(), "wechat".into(), "daily".into()],
                    enabled: Some(true),
                    change_note: Some("内置示例 Skill".into()),
                    source_session_id: None,
                    bonus_xp: 10,
                },
            ];
            for s in seeds {
                let _ = self.save_skill(s).await;
            }
        }
        let _ = fs::write(&marker, b"v1\n").await;

        let marker_v2 = self.root_dir.join(".seeded_v2");
        if !marker_v2.exists() {
            if self.get_skill("android-native-app-dev").await.is_err() {
                let _ = self
                    .save_skill(SaveSkillInput {
                        id: Some("android-native-app-dev".to_string()),
                        name: "纯原生 Android App 本地开发（方案 A）".to_string(),
                        description: "无需电脑与 Gradle，直接使用手机端 aapt2 + ART (ecj/d8/apksigner) 创建、编写、编译、安装并真机自测纯原生 Java Android 应用".to_string(),
                        instructions: r#"## 执行流程
1. 先调用 `dev_sdk_status` 确认本地编译 SDK（`aapt2`、`ecj-art.jar`、`d8-art.jar`、`apksigner-art.jar`、`android.jar`、`debug.keystore`）已就绪；若缺失且用户未提供本地压缩包或 GitHub 仓库，先询问或提示安装路径后再调用 `dev_install_sdk`。
2. 调用 `dev_init_project(project_id, app_name, package_name, template=...)` 生成零依赖原生工程骨架，可选 `template`：
   - `"app"`（默认）：标准 `MainActivity` 零依赖原生应用；
   - `"lsposed"`：compileOnly Xposed API 82 模块（含 `assets/xposed_init` 与 `HookEntry.java`）；
   - `"widget"`：桌面小组件模板（`AppWidgetProvider` + `res/xml/widget_info.xml` + `res/layout/widget_layout.xml` + `RemoteViews` + `FLAG_IMMUTABLE` + 配置 `Activity`）；
   - `"micro_tool"`：个人快捷微应用模板（卡片式本机状态速览 + 后台线程 `HttpURLConnection` 探测 + 最近记录）。
3. 使用 `dev_read_file`、`dev_write_file`、`dev_edit_file` 编写代码，严禁使用 `shell` 拼接代码文本。
4. 仅使用标准 `android.jar` Java 8 原生 API（如 `Activity`、`LinearLayout`、`ScrollView`、`GradientDrawable`、`Canvas`、`SQLiteOpenHelper`、`Notification`、`AppWidgetProvider`、`RemoteViews` 等），不要引入未预置的 AndroidX / Jetpack Compose / Material 依赖。
5. 调用 `dev_build_apk(project_id, install=false)` 编译验证；若编译报错，按行号修改后重试，编译通过后再调用 `dev_build_apk(project_id, install=true)` 安装到本机。
6. 安装后调用 `launch_app` 启动新应用，并用 `dev_read_logcat` 排查是否闪退；若开启视觉识图，可调用 `inspect_screen_visual` 验收界面排版。

## 避坑提示
- 每次修改 Java 文件优先使用 `dev_edit_file` 做局部替换，保留完整包名和 `R` 引用。
- 确保 `AndroidManifest.xml` 中主 `Activity` 与小组件 `AppWidgetProvider` `<receiver>` 均带 `android:exported="true"`，兼容 Android 12–17。"#
                            .to_string(),
                        triggers: vec![
                            "开发app".into(),
                            "写一个app".into(),
                            "编写应用".into(),
                            "编译apk".into(),
                            "android app".into(),
                            "桌面小组件".into(),
                            "微应用".into(),
                            "widget".into(),
                        ],
                        tags: vec!["dev".into(), "android".into(), "native".into()],
                        enabled: Some(true),
                        change_note: Some("内置方案 A 原生开发 Skill".into()),
                        source_session_id: None,
                        bonus_xp: 10,
                    })
                    .await;
            }
            let _ = fs::write(&marker_v2, b"v2\n").await;
        }

        let marker_v3 = self.root_dir.join(".seeded_v3");
        if !marker_v3.exists() {
            if self.get_skill("android-home-widget-dev").await.is_err() {
                let _ = self
                    .save_skill(SaveSkillInput {
                        id: Some("android-home-widget-dev".to_string()),
                        name: "桌面小组件与个人微应用工厂".to_string(),
                        description: "使用纯原生 Android SDK Java 8 模板快速生成、编译并安装桌面小组件（AppWidgetProvider）与卡片式个人快捷微应用（micro_tool）".to_string(),
                        instructions: r#"## 适用场景与模板选择
1. 先调用 `dev_sdk_status` 确认本地编译 SDK 已就绪。
2. 创建桌面小组件：调用 `dev_init_project(project_id, app_name, package_name, template="widget", description=...)`，生成：
   - `AndroidManifest.xml`（含 `android:exported="true"` 的 `MainActivity` 与 `StatusWidgetProvider` `<receiver>`）
   - `res/xml/widget_info.xml`（`appwidget-provider` 元数据，指向 `@layout/widget_layout`）
   - `res/layout/widget_layout.xml`（仅使用 `RemoteViews` 兼容控件：`LinearLayout` / `TextView`）
   - `StatusWidgetProvider.java`（继承 `AppWidgetProvider`，`PendingIntent.FLAG_IMMUTABLE`，显式广播刷新，保留 `super.onReceive`）
   - `MainActivity.java`（卡片式配置页，支持保存刷新与 Android 8+ 一键固定到桌面）
3. 创建个人微应用：调用 `dev_init_project(project_id, app_name, package_name, template="micro_tool", description=...)`，生成：
   - `QuickToolRunner.java`（本机状态速览 + 独立线程 `HttpURLConnection` GET 探测）
   - `MainActivity.java`（三张卡片 UI：本机状态、一键 HTTP 探测、最近执行记录 + 剪贴板复制）
4. 按需使用 `dev_read_file` / `dev_edit_file` 定制文案、指标或接口地址，再调用 `dev_build_apk(project_id, install=false)` 验编，通过后 `install=true` 安装。

## 关键避坑规则
- 严格遵守 Java 8 语法与纯 `android.jar` API：禁止 Gradle、AndroidX、Compose、Material3 或 Java 9+ API。
- 小组件 XML 与代码仅使用 `RemoteViews` 允许的标准视图类，禁止在 `widget_layout.xml` 中放入自定义 View 或 `Button`/`RecyclerView`。
- 网络请求必须放在后台线程（如 `ExecutorService`），并在 `onDestroy()` 中释放线程。"#
                            .to_string(),
                        triggers: vec![
                            "桌面小组件".into(),
                            "小组件".into(),
                            "widget".into(),
                            "appwidget".into(),
                            "微应用".into(),
                            "快捷工具".into(),
                            "micro_tool".into(),
                        ],
                        tags: vec!["dev".into(), "android".into(), "widget".into(), "micro_tool".into()],
                        enabled: Some(true),
                        change_note: Some("内置桌面小组件与个人微应用工厂 Skill".into()),
                        source_session_id: None,
                        bonus_xp: 10,
                    })
                    .await;
            }
            let _ = fs::write(&marker_v3, b"v3\n").await;
        }
        Ok(())
    }

    pub async fn list_skills(&self) -> Result<Vec<SkillMeta>> {
        if !self.root_dir.exists() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        let mut rd = fs::read_dir(&self.root_dir).await?;
        while let Some(entry) = rd.next_entry().await? {
            if !entry.file_type().await?.is_dir() {
                continue;
            }
            let dir = entry.path();
            if let Ok(skill) = load_skill_from_dir(&dir).await {
                out.push(skill.meta);
            }
        }
        out.sort_by(|a, b| {
            b.enabled
                .cmp(&a.enabled)
                .then_with(|| b.xp.cmp(&a.xp))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        Ok(out)
    }

    pub async fn get_skill(&self, id: &str) -> Result<Skill> {
        let clean = sanitize_skill_id(id);
        if clean.is_empty() {
            return Err(anyhow!("invalid skill id '{}'", id));
        }
        let dir = self.root_dir.join(&clean);
        if !dir.exists() {
            return Err(anyhow!("skill '{}' not found", clean));
        }
        load_skill_from_dir(&dir).await
    }

    pub async fn save_skill(&self, input: SaveSkillInput) -> Result<Skill> {
        let name = input.name.trim().to_string();
        let description = input.description.trim().to_string();
        let instructions = input.instructions.trim().to_string();
        if name.is_empty() {
            return Err(anyhow!("skill name cannot be empty"));
        }
        if instructions.is_empty() {
            return Err(anyhow!("skill instructions cannot be empty"));
        }

        let raw_id = input
            .id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&name);
        let id = sanitize_skill_id_or_slug(raw_id);
        let dir = self.root_dir.join(&id);
        let hist_dir = dir.join("history");
        fs::create_dir_all(&hist_dir)
            .await
            .with_context(|| format!("failed to create skill dir {}", dir.display()))?;

        let now = Utc::now();
        let existing = load_skill_from_dir(&dir).await.ok();

        let triggers = dedup_clean_vec(input.triggers);
        let tags = dedup_clean_vec(input.tags);

        let mut meta = if let Some(prev) = existing {
            // Archive previous version instructions before bumping
            let hist_file = hist_dir.join(format!("v{}.md", prev.meta.version));
            if !hist_file.exists() {
                let _ = fs::write(&hist_file, &prev.instructions).await;
            }
            let new_ver = prev.meta.version + 1;
            let mut m = prev.meta;
            m.name = name;
            m.description = if description.is_empty() {
                m.description
            } else {
                description
            };
            if !triggers.is_empty() {
                m.triggers = triggers;
            }
            if !tags.is_empty() {
                m.tags = tags;
            }
            if let Some(en) = input.enabled {
                m.enabled = en;
            }
            m.version = new_ver;
            m.xp = m.xp.saturating_add(input.bonus_xp.max(10));
            m.updated_at = now;
            if let Some(ref sid) = input.source_session_id {
                if !sid.is_empty() && !m.source_sessions.contains(sid) {
                    m.source_sessions.push(sid.clone());
                }
            }
            m.revisions.push(SkillRevision {
                version: new_ver,
                ts: now,
                note: input
                    .change_note
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| format!("升级至 v{}", new_ver)),
                source_session_id: input.source_session_id.clone(),
            });
            if m.revisions.len() > 30 {
                let drop_n = m.revisions.len() - 30;
                m.revisions.drain(..drop_n);
            }
            m.recompute_stage();
            m
        } else {
            let mut m = SkillMeta {
                id: id.clone(),
                name,
                description: if description.is_empty() {
                    "自定义 Android 自动化技能".to_string()
                } else {
                    description
                },
                triggers,
                tags,
                enabled: input.enabled.unwrap_or(true),
                version: 1,
                xp: input.bonus_xp,
                stage: SkillStage::Seed,
                use_count: 0,
                success_count: 0,
                fail_count: 0,
                lessons: Vec::new(),
                revisions: vec![SkillRevision {
                    version: 1,
                    ts: now,
                    note: input
                        .change_note
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "创建初始版本 v1".to_string()),
                    source_session_id: input.source_session_id.clone(),
                }],
                source_sessions: input
                    .source_session_id
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect(),
                has_macro: false,
                macro_enabled: false,
                macro_steps: 0,
                macro_replay_count: 0,
                macro_replay_success_count: 0,
                macro_fallback_count: 0,
                created_at: now,
                updated_at: now,
            };
            m.recompute_stage();
            m
        };

        meta.recompute_stage();
        let skill = Skill { meta, instructions };
        self.write_skill_files(&dir, &skill).await?;
        Ok(skill)
    }

    pub async fn set_enabled(&self, id: &str, enabled: bool) -> Result<Skill> {
        let mut skill = self.get_skill(id).await?;
        skill.meta.enabled = enabled;
        skill.meta.updated_at = Utc::now();
        let dir = self.skill_dir(&skill.meta.id);
        self.write_skill_files(&dir, &skill).await?;
        Ok(skill)
    }

    pub async fn delete_skill(&self, id: &str) -> Result<bool> {
        let clean = sanitize_skill_id(id);
        if clean.is_empty() {
            return Ok(false);
        }
        let dir = self.root_dir.join(&clean);
        if !dir.exists() {
            return Ok(false);
        }
        fs::remove_dir_all(&dir)
            .await
            .with_context(|| format!("failed to delete skill {}", dir.display()))?;
        Ok(true)
    }

    /// Record a new field-tested lesson / pitfall / user coaching feedback on an existing skill (+5 XP).
    pub async fn add_lesson(
        &self,
        id: &str,
        lesson: &str,
        kind: &str,
        session_id: Option<String>,
    ) -> Result<Skill> {
        let note = lesson.trim().to_string();
        if note.is_empty() {
            return Err(anyhow!("lesson note cannot be empty"));
        }
        let mut skill = self.get_skill(id).await?;
        let norm_kind = match kind.trim().to_ascii_lowercase().as_str() {
            "pitfall" | "warning" | "bug" => "pitfall",
            "user_feedback" | "feedback" | "coach" => "user_feedback",
            _ => "tip",
        }
        .to_string();

        if !skill.meta.lessons.iter().any(|l| l.note == note) {
            skill.meta.lessons.push(SkillLesson {
                ts: Utc::now(),
                session_id,
                kind: norm_kind,
                note,
            });
            if skill.meta.lessons.len() > 25 {
                let drop_n = skill.meta.lessons.len() - 25;
                skill.meta.lessons.drain(..drop_n);
            }
            skill.meta.xp = skill.meta.xp.saturating_add(5);
            skill.meta.recompute_stage();
            skill.meta.updated_at = Utc::now();
            let dir = self.skill_dir(&skill.meta.id);
            self.write_skill_files(&dir, &skill).await?;
        }
        Ok(skill)
    }

    /// Automatically award XP and record success/failure stats after a live agent session uses this skill.
    pub async fn record_run_outcome(
        &self,
        id: &str,
        succeeded: bool,
        session_id: &str,
    ) -> Result<Skill> {
        let mut skill = self.get_skill(id).await?;
        skill.meta.use_count = skill.meta.use_count.saturating_add(1);
        if succeeded {
            skill.meta.success_count = skill.meta.success_count.saturating_add(1);
            skill.meta.xp = skill.meta.xp.saturating_add(20);
        } else {
            skill.meta.fail_count = skill.meta.fail_count.saturating_add(1);
            // Even a failed practice run yields +5 practice XP to encourage refinement!
            skill.meta.xp = skill.meta.xp.saturating_add(5);
        }
        if !session_id.is_empty() && !skill.meta.source_sessions.contains(&session_id.to_string()) {
            skill.meta.source_sessions.push(session_id.to_string());
            if skill.meta.source_sessions.len() > 20 {
                let drop_n = skill.meta.source_sessions.len() - 20;
                skill.meta.source_sessions.drain(..drop_n);
            }
        }
        skill.meta.recompute_stage();
        skill.meta.updated_at = Utc::now();
        let dir = self.skill_dir(&skill.meta.id);
        self.write_skill_files(&dir, &skill).await?;
        Ok(skill)
    }

    /// Roll back a skill's instructions to an archived revision `v<version>.md`.
    pub async fn rollback_skill(&self, id: &str, target_version: u32) -> Result<Skill> {
        let skill = self.get_skill(id).await?;
        let hist_path = self
            .skill_dir(&skill.meta.id)
            .join("history")
            .join(format!("v{}.md", target_version));
        let prev_instructions = fs::read_to_string(&hist_path).await.with_context(|| {
            format!(
                "version v{} snapshot not found for skill '{}'",
                target_version, skill.meta.id
            )
        })?;
        self.save_skill(SaveSkillInput {
            id: Some(skill.meta.id),
            name: skill.meta.name,
            description: skill.meta.description,
            instructions: prev_instructions,
            triggers: skill.meta.triggers,
            tags: skill.meta.tags,
            enabled: Some(skill.meta.enabled),
            change_note: Some(format!("回滚恢复至 v{} 内容", target_version)),
            source_session_id: None,
            bonus_xp: 0,
        })
        .await
    }

    pub async fn export_skill_md(&self, id: &str) -> Result<String> {
        let skill = self.get_skill(id).await?;
        Ok(render_skill_md(&skill))
    }

    pub async fn import_skill_md(
        &self,
        raw_md: &str,
        id_override: Option<&str>,
    ) -> Result<Skill> {
        let (parsed_name, parsed_desc, parsed_triggers, parsed_tags, body) =
            parse_skill_md_frontmatter(raw_md);
        let name = if parsed_name.is_empty() {
            id_override.unwrap_or("imported-skill").to_string()
        } else {
            parsed_name
        };
        let id = id_override
            .filter(|s| !s.trim().is_empty())
            .map(sanitize_skill_id_or_slug)
            .unwrap_or_else(|| sanitize_skill_id_or_slug(&name));
        self.save_skill(SaveSkillInput {
            id: Some(id),
            name,
            description: if parsed_desc.is_empty() {
                "导入的自定义 SKILL.md".to_string()
            } else {
                parsed_desc
            },
            instructions: body,
            triggers: parsed_triggers,
            tags: parsed_tags,
            enabled: Some(true),
            change_note: Some("从 SKILL.md 导入".to_string()),
            source_session_id: None,
            bonus_xp: 10,
        })
        .await
    }

    /// Score and match relevant enabled skills for a user task string.
    pub async fn match_skills_for_task(&self, task: &str, max_results: usize) -> Vec<SkillMeta> {
        self.match_skills_with_scores(task, max_results)
            .await
            .into_iter()
            .map(|(_, s)| s)
            .collect()
    }

    /// Return `(score, SkillMeta)` pairs for enabled skills matching a user task string.
    pub async fn match_skills_with_scores(
        &self,
        task: &str,
        max_results: usize,
    ) -> Vec<(u32, SkillMeta)> {
        let Ok(skills) = self.list_skills().await else {
            return Vec::new();
        };
        let q = task.to_lowercase();
        let mut scored: Vec<(u32, SkillMeta)> = skills
            .into_iter()
            .filter(|s| s.enabled)
            .filter_map(|s| {
                let mut score = 0u32;
                if q.contains(&s.id.to_lowercase()) || q.contains(&s.name.to_lowercase()) {
                    score += 10;
                }
                for tr in &s.triggers {
                    let tl = tr.trim().to_lowercase();
                    if !tl.is_empty() && q.contains(&tl) {
                        score += 5;
                    }
                }
                for tag in &s.tags {
                    let tl = tag.trim().to_lowercase();
                    if tl.len() >= 2 && q.contains(&tl) {
                        score += 2;
                    }
                }
                if score > 0 {
                    Some((score, s))
                } else {
                    None
                }
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.xp.cmp(&a.1.xp)));
        scored.truncate(max_results);
        scored
    }

    pub async fn get_macro(&self, id: &str) -> Result<Option<SkillMacro>> {
        let clean = sanitize_skill_id(id);
        if clean.is_empty() {
            return Err(anyhow!("invalid skill id '{}'", id));
        }
        let path = self.skill_dir(&clean).join("macro.json");
        if !path.exists() {
            return Ok(None);
        }
        let bytes = fs::read(&path)
            .await
            .with_context(|| format!("failed to read {}", path.display()))?;
        let macro_def: SkillMacro = serde_json::from_slice(&bytes)
            .with_context(|| format!("failed to parse {}", path.display()))?;
        Ok(Some(macro_def))
    }

    pub async fn save_macro(&self, id: &str, macro_def: SkillMacro) -> Result<SkillMacro> {
        validate_and_audit_macro(&macro_def)?;
        let mut skill = self.get_skill(id).await?;
        let dir = self.skill_dir(&skill.meta.id);
        self.write_macro_file(&dir, &macro_def).await?;
        skill.meta.has_macro = true;
        skill.meta.macro_enabled = macro_def.enabled;
        skill.meta.macro_steps = macro_def.steps.len();
        skill.meta.macro_replay_count = macro_def.replay_count;
        skill.meta.macro_replay_success_count = macro_def.replay_success_count;
        skill.meta.macro_fallback_count = macro_def.fallback_count;
        skill.meta.updated_at = Utc::now();
        self.write_skill_files(&dir, &skill).await?;
        Ok(macro_def)
    }

    pub async fn delete_macro(&self, id: &str) -> Result<bool> {
        let mut skill = self.get_skill(id).await?;
        let dir = self.skill_dir(&skill.meta.id);
        let path = dir.join("macro.json");
        let existed = path.exists();
        if existed {
            let _ = fs::remove_file(&path).await;
        }
        skill.meta.has_macro = false;
        skill.meta.macro_enabled = false;
        skill.meta.macro_steps = 0;
        skill.meta.updated_at = Utc::now();
        self.write_skill_files(&dir, &skill).await?;
        Ok(existed)
    }

    pub async fn set_macro_enabled(&self, id: &str, enabled: bool) -> Result<SkillMacro> {
        let mut macro_def = self
            .get_macro(id)
            .await?
            .ok_or_else(|| anyhow!("skill '{}' has no crystallized macro", id))?;
        macro_def.enabled = enabled;
        self.save_macro(id, macro_def).await
    }

    pub async fn crystallize_macro_from_session(
        &self,
        id: &str,
        traj_store: &TrajectoryStore,
        session_id: Option<&str>,
        allow_early: bool,
    ) -> Result<SkillMacro> {
        let mut skill = self.get_skill(id).await?;
        if skill.meta.stage.level() < 3 && !allow_early {
            return Err(anyhow!(
                "skill '{}' is {} (requires Lv.3+ Proficient unless allow_early=true)",
                skill.meta.id,
                skill.meta.stage.label_zh()
            ));
        }

        let target_sid = if let Some(explicit) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
            explicit.to_string()
        } else {
            skill
                .meta
                .source_sessions
                .iter()
                .rev()
                .find(|s| !s.trim().is_empty())
                .cloned()
                .ok_or_else(|| {
                    anyhow!(
                        "skill '{}' has no recorded source_sessions; specify session_id explicitly",
                        skill.meta.id
                    )
                })?
        };

        let events = traj_store.load_events(&target_sid).await?;
        if events.is_empty() {
            return Err(anyhow!("trajectory session '{}' has no events", target_sid));
        }

        let mut macro_def =
            crystallize_macro_from_events(&events, Some(target_sid.clone()), &skill.meta.name)?;
        let prev_ver = self
            .get_macro(&skill.meta.id)
            .await
            .ok()
            .flatten()
            .map(|m| m.version)
            .unwrap_or(0);
        macro_def.version = prev_ver + 1;

        let dir = self.skill_dir(&skill.meta.id);
        self.write_macro_file(&dir, &macro_def).await?;

        let now = Utc::now();
        skill.meta.has_macro = true;
        skill.meta.macro_enabled = macro_def.enabled;
        skill.meta.macro_steps = macro_def.steps.len();
        skill.meta.macro_replay_count = 0;
        skill.meta.macro_replay_success_count = 0;
        skill.meta.macro_fallback_count = 0;
        skill.meta.xp = skill.meta.xp.saturating_add(15);
        skill.meta.recompute_stage();
        skill.meta.updated_at = now;
        if !skill.meta.source_sessions.contains(&target_sid) {
            skill.meta.source_sessions.push(target_sid.clone());
        }
        skill.meta.revisions.push(SkillRevision {
            version: skill.meta.version,
            ts: now,
            note: format!(
                "结晶确定性步骤宏 m{}（{} 步，auto_complete={}）",
                macro_def.version,
                macro_def.steps.len(),
                macro_def.auto_complete
            ),
            source_session_id: Some(target_sid),
        });
        self.write_skill_files(&dir, &skill).await?;
        Ok(macro_def)
    }

    pub async fn record_macro_outcome(&self, id: &str, succeeded: bool) -> Result<()> {
        let mut skill = self.get_skill(id).await?;
        let Some(mut macro_def) = self.get_macro(&skill.meta.id).await? else {
            return Ok(());
        };
        macro_def.replay_count = macro_def.replay_count.saturating_add(1);
        if succeeded {
            macro_def.replay_success_count = macro_def.replay_success_count.saturating_add(1);
        } else {
            macro_def.fallback_count = macro_def.fallback_count.saturating_add(1);
        }
        let dir = self.skill_dir(&skill.meta.id);
        self.write_macro_file(&dir, &macro_def).await?;
        skill.meta.has_macro = true;
        skill.meta.macro_enabled = macro_def.enabled;
        skill.meta.macro_steps = macro_def.steps.len();
        skill.meta.macro_replay_count = macro_def.replay_count;
        skill.meta.macro_replay_success_count = macro_def.replay_success_count;
        skill.meta.macro_fallback_count = macro_def.fallback_count;
        skill.meta.updated_at = Utc::now();
        self.write_skill_files(&dir, &skill).await?;
        Ok(())
    }

    async fn write_macro_file(&self, dir: &Path, macro_def: &SkillMacro) -> Result<()> {
        fs::create_dir_all(dir).await?;
        let bytes = serde_json::to_vec_pretty(macro_def)?;
        let tmp = dir.join("macro.json.tmp");
        let path = dir.join("macro.json");
        fs::write(&tmp, bytes).await?;
        fs::rename(&tmp, &path).await?;
        Ok(())
    }

    async fn write_skill_files(&self, dir: &Path, skill: &Skill) -> Result<()> {
        fs::create_dir_all(dir).await?;
        let md = render_skill_md(skill);
        let md_tmp = dir.join("SKILL.md.tmp");
        let md_path = dir.join("SKILL.md");
        fs::write(&md_tmp, md.as_bytes()).await?;
        fs::rename(&md_tmp, &md_path).await?;

        let meta_bytes = serde_json::to_vec_pretty(&skill.meta)?;
        let meta_tmp = dir.join("meta.json.tmp");
        let meta_path = dir.join("meta.json");
        fs::write(&meta_tmp, meta_bytes).await?;
        fs::rename(&meta_tmp, &meta_path).await?;
        Ok(())
    }
}

/// Compact skill catalog for prefix-cache-friendly progressive disclosure inside the system prompt.
pub fn render_catalog_for_prompt(skills: &[SkillMeta]) -> String {
    let enabled: Vec<&SkillMeta> = skills.iter().filter(|s| s.enabled).collect();
    if enabled.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "\n\nAvailable User-Cultivated Skills (Progressive Disclosure):\n\
         - When a user's request matches any skill below, call `load_skill(skill_id)` FIRST to read its verified SOP & lessons.\n\
         - When you discover a reusable device/app quirk or pitfall while executing a skill, call `record_skill_lesson(skill_id, lesson, kind)` to help the skill grow.\n\
         - When the user asks you to teach, remember, or cultivate a new repeatable workflow as a skill, call `save_skill(...)`.\n",
    );
    for s in enabled.iter().take(24) {
        let triggers_str = if s.triggers.is_empty() {
            String::new()
        } else {
            format!(" | triggers: {}", s.triggers.join(", "))
        };
        out.push_str(&format!(
            "- `{}` ({}, v{}, {}): {}{}\n",
            s.id,
            s.name,
            s.version,
            s.stage.label_zh(),
            s.description,
            triggers_str
        ));
    }
    out
}

/// Full skill payload returned by `load_skill` or preloaded during practice.
pub fn render_skill_for_agent(skill: &Skill) -> String {
    let mut out = format!(
        "<skill id=\"{}\" name=\"{}\" version=\"v{}\" stage=\"{}\">\n{}\n",
        skill.meta.id,
        skill.meta.name,
        skill.meta.version,
        skill.meta.stage.label_zh(),
        skill.instructions.trim()
    );
    if !skill.meta.lessons.is_empty() {
        out.push_str("\n## Accumulated Field Lessons & Pitfalls\n");
        for l in skill.meta.lessons.iter().rev().take(10).rev() {
            out.push_str(&format!("- [{}] {}\n", l.kind, l.note));
        }
    }
    out.push_str("</skill>");
    out
}

/// AI-powered Skill Cultivation Engine:
/// 1. Distill real phone trajectories (`events.jsonl`) into brand-new or upgraded skills.
/// 2. Bootstrap skills from natural-language ideas or evolve existing skills from user coaching feedback.
pub struct SkillCultivator;

impl SkillCultivator {
    /// Distill a recorded trajectory session into a new Skill or evolve an existing `target_skill_id`.
    pub async fn cultivate_from_session(
        model: Arc<dyn ModelProvider>,
        traj_store: &TrajectoryStore,
        skill_store: &SkillStore,
        session_id: &str,
        target_skill_id: Option<&str>,
        user_feedback: Option<&str>,
        name_hint: Option<&str>,
    ) -> Result<Skill> {
        let meta = traj_store
            .read_meta(session_id)
            .await
            .with_context(|| format!("session '{}' not found", session_id))?;
        let events = traj_store.load_events(session_id).await?;
        let digest = build_trajectory_digest(&meta, &events);

        let existing = match target_skill_id.filter(|s| !s.trim().is_empty()) {
            Some(sid) => skill_store.get_skill(sid).await.ok(),
            None => None,
        };

        let mut user_prompt = String::new();
        if let Some(ref ex) = existing {
            user_prompt.push_str(&format!(
                "请根据下面这次真实手机执行轨迹，**进化升级**已有 Skill `{}`（当前 v{}）。保留有效步骤，修复本次遇到的坑点/卡死点，并吸收用户反馈。\n\n\
                 ### 现有 Skill 内容\nID: {}\nName: {}\nDescription: {}\nTriggers: {:?}\nTags: {:?}\nInstructions:\n{}\n\n",
                ex.meta.name,
                ex.meta.version,
                ex.meta.id,
                ex.meta.name,
                ex.meta.description,
                ex.meta.triggers,
                ex.meta.tags,
                ex.instructions
            ));
        } else {
            user_prompt.push_str(
                "请根据下面这次真实 Android 手机执行轨迹，提炼培养一个**可复用的高质量 Skill**。\n\
                 剥离一次性具体参数（改写成通用占位或灵活指导），精准记录关键 App 包名、有效按钮文字、必经步骤、以及避坑经验。\n\n",
            );
            if let Some(hint) = name_hint.filter(|s| !s.trim().is_empty()) {
                user_prompt.push_str(&format!("期望 Skill 名称：{}\n\n", hint.trim()));
            }
        }

        if let Some(fb) = user_feedback.filter(|s| !s.trim().is_empty()) {
            user_prompt.push_str(&format!("### 用户培养指导 / 复盘反馈\n{}\n\n", fb.trim()));
        }

        user_prompt.push_str(&format!("### 执行轨迹摘要\n{}\n", digest));

        let messages = vec![
            ChatMessage::system(CULTIVATOR_SYSTEM_PROMPT),
            ChatMessage::user(mh_policy::redact_pii_text(&user_prompt)),
        ];

        let resp = model.chat(&messages, &[]).await?;
        let raw_text = resp
            .content
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| anyhow!("cultivator model returned empty response"))?;

        let draft = parse_cultivated_json(raw_text)?;
        let final_id = existing
            .as_ref()
            .map(|e| e.meta.id.clone())
            .or_else(|| target_skill_id.filter(|s| !s.trim().is_empty()).map(sanitize_skill_id_or_slug))
            .unwrap_or_else(|| sanitize_skill_id_or_slug(&draft.id_or_name()));

        let bonus_xp = if existing.is_some() { 20 } else { 25 };
        let mut skill = skill_store
            .save_skill(SaveSkillInput {
                id: Some(final_id),
                name: draft.name,
                description: draft.description,
                instructions: draft.instructions,
                triggers: draft.triggers,
                tags: draft.tags,
                enabled: Some(true),
                change_note: Some(draft.change_note.unwrap_or_else(|| {
                    if existing.is_some() {
                        format!("基于轨迹 {} 复盘进化", session_id)
                    } else {
                        format!("从轨迹 {} 提炼培养", session_id)
                    }
                })),
                source_session_id: Some(session_id.to_string()),
                bonus_xp,
            })
            .await?;

        for lesson in draft.lessons {
            if !lesson.trim().is_empty() {
                if let Ok(updated) = skill_store
                    .add_lesson(&skill.meta.id, &lesson, "pitfall", Some(session_id.to_string()))
                    .await
                {
                    skill = updated;
                }
            }
        }

        if let Some(fb) = user_feedback.filter(|s| !s.trim().is_empty()) {
            if let Ok(updated) = skill_store
                .add_lesson(&skill.meta.id, fb, "user_feedback", Some(session_id.to_string()))
                .await
            {
                skill = updated;
            }
        }

        Ok(skill)
    }

    /// Bootstrap a new Skill from a natural-language goal OR evolve an existing Skill from coaching feedback.
    pub async fn cultivate_from_goal(
        model: Arc<dyn ModelProvider>,
        skill_store: &SkillStore,
        goal: &str,
        notes: Option<&str>,
        target_skill_id: Option<&str>,
    ) -> Result<Skill> {
        let existing = match target_skill_id.filter(|s| !s.trim().is_empty()) {
            Some(sid) => skill_store.get_skill(sid).await.ok(),
            None => None,
        };

        let mut user_prompt = String::new();
        if let Some(ref ex) = existing {
            user_prompt.push_str(&format!(
                "请根据用户的最新指导意见，优化并进化已有 Skill `{}`（v{}）。\n\n\
                 ### 现有 Skill\nID: {}\nName: {}\nDescription: {}\nTriggers: {:?}\nTags: {:?}\nInstructions:\n{}\n\n\
                 ### 用户新的培养 / 修正要求\n{}\n",
                ex.meta.name,
                ex.meta.version,
                ex.meta.id,
                ex.meta.name,
                ex.meta.description,
                ex.meta.triggers,
                ex.meta.tags,
                ex.instructions,
                goal.trim()
            ));
        } else {
            user_prompt.push_str(&format!(
                "请帮用户培育一个全新的 MinHarness Android 自动化 Skill。\n\n### 用户想培养的能力目标\n{}\n",
                goal.trim()
            ));
        }

        if let Some(extra) = notes.filter(|s| !s.trim().is_empty()) {
            user_prompt.push_str(&format!("\n### 补充要求 / 习惯偏好\n{}\n", extra.trim()));
        }

        let messages = vec![
            ChatMessage::system(CULTIVATOR_SYSTEM_PROMPT),
            ChatMessage::user(mh_policy::redact_pii_text(&user_prompt)),
        ];

        let resp = model.chat(&messages, &[]).await?;
        let raw_text = resp
            .content
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| anyhow!("cultivator model returned empty response"))?;

        let draft = parse_cultivated_json(raw_text)?;
        let final_id = existing
            .as_ref()
            .map(|e| e.meta.id.clone())
            .or_else(|| target_skill_id.filter(|s| !s.trim().is_empty()).map(sanitize_skill_id_or_slug))
            .unwrap_or_else(|| sanitize_skill_id_or_slug(&draft.id_or_name()));

        let mut skill = skill_store
            .save_skill(SaveSkillInput {
                id: Some(final_id),
                name: draft.name,
                description: draft.description,
                instructions: draft.instructions,
                triggers: draft.triggers,
                tags: draft.tags,
                enabled: Some(true),
                change_note: Some(draft.change_note.unwrap_or_else(|| {
                    if existing.is_some() {
                        "根据用户反馈迭代进化".to_string()
                    } else {
                        "通过 AI 目标引导培育生成".to_string()
                    }
                })),
                source_session_id: None,
                bonus_xp: 15,
            })
            .await?;

        for lesson in draft.lessons {
            if !lesson.trim().is_empty() {
                if let Ok(updated) = skill_store
                    .add_lesson(&skill.meta.id, &lesson, "tip", None)
                    .await
                {
                    skill = updated;
                }
            }
        }
        if existing.is_some() && !goal.trim().is_empty() {
            if let Ok(updated) = skill_store
                .add_lesson(&skill.meta.id, goal.trim(), "user_feedback", None)
                .await
            {
                skill = updated;
            }
        }

        Ok(skill)
    }
}

const CULTIVATOR_SYSTEM_PROMPT: &str = r###"You are the Skill Cultivator for MinHarness, an Android GUI & Root/KernelSU automation agent.
Your job is to distill real execution trajectories or user instructions into crisp, reusable, battle-ready MinHarness Skills.

MinHarness built-in tools that skills can reference:
- GUI: `launch_app(query)`, `open_uri(uri)`, `tap(element_id/x/y)`, `double_tap`, `long_press`, `scroll_element`, `swipe`, `type_text`, `press_key`, `wake_screen`, `wait`, `inspect_screen_visual`, `ask_user`, `done`, `fail`
- Root/System: `probe_system(scope)`, `create_ksu_module`, `ksu_module`, `download_github_release`, `read_notifications`, `clipboard`, `shell`

Output STRICTLY ONE valid JSON object (no surrounding prose outside JSON) with this schema:
{
  "id": "kebab-case-ascii-slug",
  "name": "简洁中文或双语技能标题",
  "description": "一句话说明何时应该触发本技能",
  "triggers": ["关键词1", "App名称或包名"],
  "tags": ["gui", "daily"],
  "instructions": "## 执行步骤\n1. ...\n\n## 避坑与安全边界\n- ...",
  "lessons": ["可选：本次轨迹中总结出的1-3条关键避坑经验"],
  "change_note": "本次创建或进化的简要变更说明"
}

Rules:
- Never embed hardcoded passwords, personal tokens, or destructive shell commands (`rm -rf`, `fastboot`, `reboot`, `mkfs`).
- Keep `instructions` concise, actionable, structured in Markdown, and directly executable by an Android automation agent.
- Prefer semantic element labels and MinHarness tools over brittle raw screen coordinates."###;

#[derive(Debug, Deserialize)]
struct CultivatedDraft {
    #[serde(default)]
    id: String,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    triggers: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    instructions: String,
    #[serde(default)]
    lessons: Vec<String>,
    #[serde(default)]
    change_note: Option<String>,
}

impl CultivatedDraft {
    fn id_or_name(&self) -> String {
        if !self.id.trim().is_empty() {
            self.id.clone()
        } else {
            self.name.clone()
        }
    }
}

fn parse_cultivated_json(raw: &str) -> Result<CultivatedDraft> {
    let trimmed = raw.trim();
    // Strip ```json ... ``` fences if model wrapped output
    let candidate = if let Some(start) = trimmed.find("```") {
        let rest = &trimmed[start + 3..];
        let after_lang = rest
            .find('\n')
            .map(|i| &rest[i + 1..])
            .unwrap_or(rest);
        if let Some(end) = after_lang.rfind("```") {
            after_lang[..end].trim()
        } else {
            after_lang.trim()
        }
    } else {
        trimmed
    };

    if let Ok(parsed) = serde_json::from_str::<CultivatedDraft>(candidate) {
        return Ok(parsed);
    }
    // Fallback: extract outermost `{ ... }`
    if let (Some(l), Some(r)) = (candidate.find('{'), candidate.rfind('}')) {
        if r > l {
            let slice = &candidate[l..=r];
            if let Ok(parsed) = serde_json::from_str::<CultivatedDraft>(slice) {
                return Ok(parsed);
            }
        }
    }
    warn!("failed to parse cultivator JSON");
    Err(anyhow!(
        "Skill 培养模型未返回合法 JSON 格式，请重试或切换模型"
    ))
}

fn build_trajectory_digest(
    meta: &crate::trajectory::SessionMeta,
    events: &[crate::events::TimestampedEvent],
) -> String {
    let mut out = format!(
        "Session: {}\nOriginal Task: {}\nModel: {}\nFinal Status: {:?}\nSteps: {}\nFinal Summary: {}\n\nStep Timeline:\n",
        meta.session_id, meta.task, meta.model, meta.status, meta.total_steps, meta.summary
    );

    for ev in events {
        match &ev.event {
            HarnessEvent::StepObserved {
                step,
                foreground_package,
                foreground_activity,
                node_count,
                ..
            } => {
                out.push_str(&format!(
                    "- [Step {} Observe] {}/{} ({} nodes)\n",
                    step, foreground_package, foreground_activity, node_count
                ));
            }
            HarnessEvent::ModelResponded {
                step, tool_calls, ..
            } => {
                for tc in tool_calls {
                    let args_clip: String = mh_policy::redact_record_text(&tc.function.arguments)
                        .chars().take(240).collect();
                    out.push_str(&format!(
                        "- [Step {} Call] {}({})\n",
                        step, tc.function.name, args_clip
                    ));
                }
            }
            HarnessEvent::ActionExecuted {
                step, ok, output, ..
            } => {
                let out_clip: String = mh_policy::redact_record_text(output).chars().take(260).collect();
                out.push_str(&format!(
                    "- [Step {} Result ok={}] {}\n",
                    step,
                    ok,
                    out_clip.replace('\n', " ")
                ));
            }
            HarnessEvent::StuckWarning {
                step,
                identical_count,
            } => {
                out.push_str(&format!(
                    "- [Step {} STUCK WARNING] count={}\n",
                    step, identical_count
                ));
            }
            HarnessEvent::ApprovalRequested { step, reason, .. } => {
                out.push_str(&format!("- [Step {} HITL Approval] {}\n", step, reason));
            }
            _ => {}
        }
        if out.len() > 13_500 {
            out.push_str("... (truncated remaining events)\n");
            break;
        }
    }
    out
}

async fn load_skill_from_dir(dir: &Path) -> Result<Skill> {
    let md_path = dir.join("SKILL.md");
    let meta_path = dir.join("meta.json");
    let fallback_id = dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("skill")
        .to_string();

    let raw_md = if md_path.exists() {
        fs::read_to_string(&md_path).await.unwrap_or_default()
    } else {
        String::new()
    };
    let (fm_name, fm_desc, fm_triggers, fm_tags, body) = parse_skill_md_frontmatter(&raw_md);

    let meta = if meta_path.exists() {
        let bytes = fs::read(&meta_path).await?;
        let mut m: SkillMeta = serde_json::from_slice(&bytes)?;
        if m.id.trim().is_empty() {
            m.id = fallback_id;
        }
        m.recompute_stage();
        m
    } else if md_path.exists() {
        let now = Utc::now();
        SkillMeta {
            id: fallback_id.clone(),
            name: if fm_name.is_empty() {
                fallback_id
            } else {
                fm_name
            },
            description: fm_desc,
            triggers: fm_triggers,
            tags: fm_tags,
            enabled: true,
            version: 1,
            xp: 0,
            stage: SkillStage::Seed,
            use_count: 0,
            success_count: 0,
            fail_count: 0,
            lessons: Vec::new(),
            revisions: Vec::new(),
            source_sessions: Vec::new(),
            has_macro: false,
            macro_enabled: false,
            macro_steps: 0,
            macro_replay_count: 0,
            macro_replay_success_count: 0,
            macro_fallback_count: 0,
            created_at: now,
            updated_at: now,
        }
    } else {
        return Err(anyhow!("not a skill directory: {}", dir.display()));
    };

    Ok(Skill {
        meta,
        instructions: body,
    })
}

fn render_skill_md(skill: &Skill) -> String {
    let mut out = String::from("---\n");
    out.push_str(&format!("id: {}\n", skill.meta.id));
    out.push_str(&format!("name: {}\n", yaml_escape(&skill.meta.name)));
    out.push_str(&format!(
        "description: {}\n",
        yaml_escape(&skill.meta.description)
    ));
    if !skill.meta.triggers.is_empty() {
        out.push_str(&format!(
            "triggers: {}\n",
            serde_json::to_string(&skill.meta.triggers).unwrap_or_else(|_| "[]".into())
        ));
    }
    if !skill.meta.tags.is_empty() {
        out.push_str(&format!(
            "tags: {}\n",
            serde_json::to_string(&skill.meta.tags).unwrap_or_else(|_| "[]".into())
        ));
    }
    out.push_str("---\n\n");
    out.push_str(skill.instructions.trim());
    out.push('\n');
    out
}

fn yaml_escape(s: &str) -> String {
    let clean = s.replace('\n', " ").replace('\r', "");
    if clean.contains(':') || clean.contains('#') || clean.starts_with('"') || clean.starts_with('[') {
        format!("\"{}\"", clean.replace('"', "\\\""))
    } else {
        clean
    }
}

pub fn parse_skill_md_frontmatter(
    raw: &str,
) -> (String, String, Vec<String>, Vec<String>, String) {
    let trimmed = raw.trim_start_matches('\u{feff}');
    if let Some(rest) = trimmed.strip_prefix("---\n").or_else(|| trimmed.strip_prefix("---\r\n")) {
        if let Some(end_idx) = rest.find("\n---") {
            let fm = &rest[..end_idx];
            let after = &rest[end_idx + 4..];
            let body = after.trim_start_matches(['\r', '\n']).to_string();

            let mut name = String::new();
            let mut desc = String::new();
            let mut triggers = Vec::new();
            let mut tags = Vec::new();

            for line in fm.lines() {
                if let Some((k, v)) = line.split_once(':') {
                    let key = k.trim().to_ascii_lowercase();
                    let val = unquote_yaml(v.trim());
                    match key.as_str() {
                        "name" => name = val,
                        "description" => desc = val,
                        "triggers" => triggers = parse_yaml_list(v.trim()),
                        "tags" => tags = parse_yaml_list(v.trim()),
                        _ => {}
                    }
                }
            }
            return (name, desc, triggers, tags, body);
        }
    }
    (String::new(), String::new(), Vec::new(), Vec::new(), raw.trim().to_string())
}

fn unquote_yaml(s: &str) -> String {
    let t = s.trim();
    if (t.starts_with('"') && t.ends_with('"') && t.len() >= 2)
        || (t.starts_with('\'') && t.ends_with('\'') && t.len() >= 2)
    {
        t[1..t.len() - 1].replace("\\\"", "\"")
    } else {
        t.to_string()
    }
}

fn parse_yaml_list(raw: &str) -> Vec<String> {
    if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(raw) {
        return arr
            .into_iter()
            .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .collect();
    }
    raw.trim_matches(|c| c == '[' || c == ']')
        .split([',', '，'])
        .map(|s| unquote_yaml(s.trim()))
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn sanitize_skill_id(s: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in s.trim().chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() || lower == '_' {
            out.push(lower);
            prev_dash = false;
        } else if (lower == '-' || lower == ' ') && !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').chars().take(48).collect()
}

pub fn sanitize_skill_id_or_slug(raw: &str) -> String {
    let clean = sanitize_skill_id(raw);
    if clean.len() >= 2 {
        return clean;
    }
    // Deterministic short hash for pure-Chinese names without ASCII letters
    let mut h: u64 = 14695981039346656037;
    for b in raw.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(1099511628211);
    }
    format!("skill-{:08x}", (h & 0xffff_ffff) as u32)
}

fn dedup_clean_vec(items: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        let t = item.trim().to_string();
        if !t.is_empty() && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(&t)) {
            out.push(t);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use mh_model::{ModelResponse, TokenUsage, ToolDefinition};
    use uuid::Uuid;

    struct FakeCultivatorModel;

    #[async_trait]
    impl ModelProvider for FakeCultivatorModel {
        fn model_name(&self) -> &str {
            "fake-cultivator"
        }

        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _tools: &[ToolDefinition],
        ) -> Result<ModelResponse> {
            Ok(ModelResponse {
                content: Some(
                    r###"```json
{
  "id": "jd-daily-checkin",
  "name": "京东每日签到领京豆",
  "description": "打开京东并完成每日签到领京豆",
  "triggers": ["京东", "签到", "京豆"],
  "tags": ["gui", "daily"],
  "instructions": "## 执行步骤\n1. launch_app(\"京东\")\n2. 点击「我的」再点「签到领京豆」",
  "lessons": ["首次启动如遇广告弹窗需先点右上角跳过"],
  "change_note": "从目标自动培育 v1"
}
```"###
                    .to_string(),
                ),
                reasoning_content: None,
                tool_calls: vec![],
                usage: TokenUsage::default(),
            })
        }
    }

    #[tokio::test]
    async fn skill_lifecycle_evolution_xp_and_rollback_work() {
        let tmp = std::env::temp_dir().join(format!("mh_skills_test_{}", Uuid::new_v4()));
        let store = SkillStore::new(&tmp);

        let s1 = store
            .save_skill(SaveSkillInput {
                id: Some("wifi-reset".into()),
                name: "Wi-Fi 快速重连".into(),
                description: "开关 Wi-Fi 恢复网络".into(),
                instructions: "Step 1: open settings".into(),
                triggers: vec!["wifi".into(), "断网".into()],
                tags: vec!["network".into()],
                enabled: Some(true),
                change_note: Some("init".into()),
                source_session_id: None,
                bonus_xp: 0,
            })
            .await
            .unwrap();
        assert_eq!(s1.meta.version, 1);
        assert_eq!(s1.meta.stage, SkillStage::Seed);

        let s2 = store
            .save_skill(SaveSkillInput {
                id: Some("wifi-reset".into()),
                name: "Wi-Fi 快速重连".into(),
                description: "开关 Wi-Fi 恢复网络".into(),
                instructions: "Step 1: open settings\nStep 2: toggle wifi".into(),
                triggers: vec!["wifi".into(), "断网".into()],
                tags: vec!["network".into()],
                enabled: Some(true),
                change_note: Some("added step 2".into()),
                source_session_id: Some("sess_1".into()),
                bonus_xp: 20,
            })
            .await
            .unwrap();
        assert_eq!(s2.meta.version, 2);
        assert_eq!(s2.meta.stage, SkillStage::Sprout);

        // Practice runs award XP and advance maturity stage
        for i in 0..4 {
            store
                .record_run_outcome("wifi-reset", true, &format!("s_{}", i))
                .await
                .unwrap();
        }
        let s_prog = store.get_skill("wifi-reset").await.unwrap();
        assert_eq!(s_prog.meta.stage, SkillStage::Proficient);
        assert_eq!(s_prog.meta.success_count, 4);

        // Rollback to v1
        let rolled = store.rollback_skill("wifi-reset", 1).await.unwrap();
        assert_eq!(rolled.meta.version, 3);
        assert_eq!(rolled.instructions, "Step 1: open settings");

        // Task matching
        let matched = store.match_skills_for_task("手机好像断网了帮我重连 wifi", 3).await;
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].id, "wifi-reset");

        // AI Cultivation from goal
        let cultivated = SkillCultivator::cultivate_from_goal(
            Arc::new(FakeCultivatorModel),
            &store,
            "帮我培养一个京东每日签到的技能",
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(cultivated.meta.id, "jd-daily-checkin");
        assert_eq!(cultivated.meta.lessons.len(), 1);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn m4_seed_skills_include_widget_and_micro_tool_idempotently() {
        let tmp = std::env::temp_dir().join(format!("mh-skills-m4-{}", Uuid::new_v4()));
        let store = SkillStore::new(&tmp);
        store.ensure_seed_skills().await.unwrap();
        store.ensure_seed_skills().await.unwrap();

        let native_dev = store.get_skill("android-native-app-dev").await.unwrap();
        assert!(native_dev.instructions.contains("widget"));
        assert!(native_dev.instructions.contains("micro_tool"));
        assert!(native_dev.meta.triggers.iter().any(|t| t == "桌面小组件"));

        let widget_dev = store.get_skill("android-home-widget-dev").await.unwrap();
        assert!(widget_dev.instructions.contains("AppWidgetProvider"));
        assert!(widget_dev.instructions.contains("micro_tool"));
        assert!(widget_dev.instructions.contains("FLAG_IMMUTABLE"));
        assert_eq!(widget_dev.meta.version, 1);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
