package com.minharness.app;

import org.json.JSONObject;

/**
 * Pure static Chinese formatting helpers for agent actions, statuses, and approval previews.
 */
final class ChatActionFormatter {
    private ChatActionFormatter() {}

    static String formatMaxStepsNotice(String rawSummary, int totalSteps) {
        if (rawSummary == null || rawSummary.trim().isEmpty()
            || rawSummary.trim().startsWith("reached max_steps")) {
            return "已达到单次任务步数上限（已执行 " + totalSteps + " 步），任务已暂停。点击下方「继续执行」可接着当前进度继续运行，或选择「无限制继续」。";
        }
        return rawSummary.trim();
    }

    static String formatStatusErrorNotice(String status, String rawSummary) {
        String s = rawSummary == null ? "" : rawSummary.trim();
        if ("cancelled".equals(status)) {
            if (s.isEmpty() || "cancelled by user or hardware kill switch".equals(s)) {
                return "[已取消] 任务已被用户或硬件急停中断";
            }
            if (s.startsWith("cancelled")) {
                return "[已取消] 任务已取消";
            }
            return "[已取消] " + s;
        }
        if ("failed".equals(status)) {
            String base;
            if (s.startsWith("model call error:")) {
                base = "[执行失败] 模型调用失败：" + s.substring("model call error:".length()).trim();
            } else if (s.startsWith("initial screen observation failed:")) {
                base = "[执行失败] 初始屏幕观察失败：" + s.substring("initial screen observation failed:".length()).trim();
            } else if (s.startsWith("stopped: exceeded max_prompt_tokens budget")) {
                return "[已停止] 超出单次任务 Prompt Token 预算";
            } else {
                base = s.isEmpty() ? "[执行失败] 任务未能完成" : ("[执行失败] " + s);
            }
            String lower = s.toLowerCase();
            if (lower.contains("tool_call_id")
                || lower.contains("insufficient tool messages")
                || (lower.contains("tool_use") && lower.contains("tool_result"))) {
                return base + "\n\n提示：当前会话的工具调用上下文不完整，建议点击右上角「新建对话」后重试。";
            }
            return base;
        }
        if ("max_steps_reached".equals(status)) {
            return formatMaxStepsNotice(s, 0);
        }
        return s.isEmpty() ? "任务未完成" : ("[" + status + "] " + s);
    }

    // === Friendly Chinese Action Formatting ===

    static String formatRiskBadge(String risk) {
        if (risk == null || risk.isEmpty() || "null".equals(risk)) return "";
        String r = risk.toLowerCase();
        if ("critical".equals(r)) return " [极高危]";
        if ("high".equals(r)) return " [高危]";
        if ("medium".equals(r)) return " [中危]";
        if ("low".equals(r)) return " [低危·只读]";
        return "";
    }

    static String formatApprovalActionPreview(JSONObject actionObj) {
        if (actionObj == null) return "";
        String kind = actionObj.optString("action", "");
        if ("shell".equals(kind)) {
            return (actionObj.optBoolean("as_root", false) ? "[ROOT] $ " : "$ ")
                + actionObj.optString("command", "");
        }
        if ("ksu_module".equals(kind)) {
            return "ksud module " + actionObj.optString("operation", "")
                + " " + actionObj.optString("target", "");
        }
        if ("download_github_release".equals(kind)) {
            return "GitHub: " + actionObj.optString("repo", "")
                + (actionObj.has("asset_pattern") ? " (" + actionObj.optString("asset_pattern", "") + ")" : "");
        }
        if ("dev_install_sdk".equals(kind)) {
            String loc = actionObj.optString("local_archive", "").trim();
            if (!loc.isEmpty()) return "SDK Archive: " + loc;
            return "GitHub SDK: " + actionObj.optString("repo", "");
        }
        if ("dev_build_apk".equals(kind)) {
            return "Build & Install APK: " + actionObj.optString("project_id", "");
        }
        if ("open_uri".equals(kind)) {
            return "URI: " + actionObj.optString("uri", "");
        }
        if ("tap".equals(kind) || "double_tap".equals(kind) || "long_press".equals(kind)) {
            if (!actionObj.isNull("element_id")) {
                return kind + " element #" + actionObj.optInt("element_id");
            }
            return kind + " (" + actionObj.optInt("x") + ", " + actionObj.optInt("y") + ")";
        }
        if ("ask_user".equals(kind)) {
            return "";
        }
        return actionObj.toString();
    }

    static String formatActionHuman(String name, String argsJson) {
        try {
            JSONObject a = (argsJson == null || argsJson.isEmpty()) ? new JSONObject() : new JSONObject(argsJson);
            switch (name) {
                case "launch_app": return "打开应用「" + a.optString("query") + "」";
                case "open_uri": return "跳转链接 " + a.optString("uri");
                case "tap":
                    if (a.has("element_id")) return "点击元素 #" + a.optInt("element_id");
                    return "点击坐标 (" + a.optInt("x") + "," + a.optInt("y") + ")";
                case "double_tap":
                    if (a.has("element_id")) return "双击元素 #" + a.optInt("element_id");
                    return "双击坐标 (" + a.optInt("x") + "," + a.optInt("y") + ")";
                case "long_press": return "长按屏幕";
                case "scroll_element":
                    return "向" + a.optString("direction", "down") + "滚动"
                        + (a.has("element_id") ? "容器 #" + a.optInt("element_id") : "屏幕");
                case "swipe":
                    return a.optInt("y1") > a.optInt("y2") ? "向上滑动翻页" : "向下滑动屏幕";
                case "type_text": return "输入「" + a.optString("text") + "」";
                case "press_key":
                    String k = a.optString("key");
                    if ("BACK".equals(k)) return "返回上一页";
                    if ("HOME".equals(k)) return "回到桌面";
                    if ("ENTER".equals(k)) return "按下回车";
                    return "按键 " + k;
                case "wake_screen": return "唤醒手机屏幕";
                case "observe_screen": return "按需查看当前屏幕";
                case "inspect_screen_visual": return "视觉识别当前屏幕";
                case "web_fetch": return "抓取网页 " + a.optString("url");
                case "web_search": return "联网搜索「" + a.optString("query") + "」";
                case "read_notifications": return "读取系统通知栏";
                case "clipboard":
                    return "get".equals(a.optString("operation")) ? "读取剪贴板" : "写入剪贴板";
                case "wait": return "等待页面加载";
                case "probe_system":
                    String sc = a.optString("scope", "all");
                    if ("battery".equals(sc)) return "直读内核电池电量计";
                    if ("hardware".equals(sc)) return "探测 SoC / CPU / GPU 硬件";
                    if ("ksu".equals(sc)) return "检查 KernelSU 与已装模块";
                    return "探测系统底层与 Root 环境";
                case "create_ksu_module":
                    return "打包 KSU 模块「" + a.optString("name", a.optString("id")) + "」";
                case "ksu_module":
                    return "KernelSU 模块 " + a.optString("operation") + " " + a.optString("target");
                case "download_github_release":
                    return "下载 GitHub Release (" + a.optString("repo") + ")";
                case "shell":
                    String purpose = a.optString("purpose", "").trim();
                    String prefix = a.optBoolean("as_root", false) ? "Root Shell：" : "Shell：";
                    if (!purpose.isEmpty()) {
                        return prefix + purpose;
                    }
                    String cmd = a.optString("command", "");
                    if (cmd.length() > 64) cmd = cmd.substring(0, 63) + "…";
                    return prefix + cmd;
                case "list_skills":
                    return "检索技能库";
                case "load_skill":
                    return "载入 Skill「" + a.optString("skill_id") + "」";
                case "save_skill":
                    return "保存/进化 Skill「" + a.optString("name", a.optString("id")) + "」";
                case "record_skill_lesson":
                    return "记录 Skill 避坑经验";
                case "dev_sdk_status":
                    return "检查本地 Android 编译工具链";
                case "dev_install_sdk":
                    return "安装本地原生编译 SDK";
                case "dev_init_project": {
                    String tpl = a.optString("template", "").trim().toLowerCase(java.util.Locale.US);
                    String pid = a.optString("project_id");
                    if ("lsposed".equals(tpl) || "xposed".equals(tpl)) {
                        return "创建 LSPosed 模块「" + pid + "」";
                    }
                    if ("widget".equals(tpl) || "appwidget".equals(tpl)) {
                        return "创建桌面小组件「" + pid + "」";
                    }
                    if ("micro_tool".equals(tpl) || "micro-tool".equals(tpl) || "microtool".equals(tpl)) {
                        return "创建个人微应用「" + pid + "」";
                    }
                    return "创建原生工程「" + pid + "」";
                }
                case "dev_list_files":
                    return "列出工程文件";
                case "dev_read_file":
                    return "读取代码 " + a.optString("path");
                case "dev_write_file":
                    return "写入代码 " + a.optString("path");
                case "dev_edit_file":
                    return "修改代码 " + a.optString("path");
                case "dev_build_apk":
                    return (a.optBoolean("install", false) ? "编译并安装 APK「" : "编译 APK「")
                        + a.optString("project_id") + "」";
                case "dev_read_logcat":
                    return "读取 Logcat 日志";
                case "dev_inspect_app":
                    return "探测目标应用与 LSPosed 日志";
                case "virtual_display":
                    return "虚拟屏控制 (" + a.optString("operation") + ")";
                case "probe_forensics":
                    return "功耗/唤醒/帧率采样 (" + a.optString("focus", "all") + ")";
                case "kvm_status":
                    return "探测 L3 物理 KVM 与 USB 状态";
                case "kvm_usb_gadget":
                    return "restore".equalsIgnoreCase(a.optString("profile"))
                        ? "安全恢复手机默认 USB 模式"
                        : "切换 USB Gadget 模式 (" + a.optString("profile") + ")";
                case "kvm_iso":
                    return "USB 虚拟光驱 (" + a.optString("operation") + ")";
                case "kvm_capture_camera":
                    return "拍照观察外接电脑屏幕";
                case "kvm_hid_key":
                    return "物理键盘按键 (" + a.optString("keys") + ")";
                case "kvm_hid_type":
                    return "物理键盘输入 ASCII 文本";
                case "kvm_hid_mouse":
                    return "jiggle".equalsIgnoreCase(a.optString("operation"))
                        ? "物理鼠标防锁屏轻晃"
                        : "物理鼠标 (" + a.optString("operation") + ")";
                case "read_spilled_output": return "分页检索长输出 (" + a.optString("spill_id") + ")";
                case "memory_save": return "写入小本本记忆「" + a.optString("key") + "」";
                case "memory_search": return "检索小本本记忆 (" + a.optString("query", "") + ")";
                case "memory_delete": return "删除记忆 (" + a.optString("id") + ")";
                case "update_todo": return "更新任务清单进度";
                case "job_start": return "启动后台长任务「" + a.optString("label", a.optString("kind")) + "」";
                case "job_status": return "查询后台任务进度";
                case "job_cancel": return "取消后台任务 (" + a.optString("job_id") + ")";
                case "delegate_subagent":
                    return (a.optBoolean("virtual_display", false) ? "后台虚拟屏委派子Agent：" : "委派子Agent：")
                        + a.optString("goal", "");
                case "mcp_list_tools": return "列出外部 MCP 服务工具";
                case "mcp_call_tool":
                    return "调用外部 MCP「" + a.optString("server_id") + "/" + a.optString("tool_name") + "」";
                case "ask_user": return "请求人工接管";
                case "done": return "整理结果并完成";
                case "fail": return "中止任务";
                default: return name;
            }
        } catch (Exception e) {
            return name;
        }
    }

    static String shortAppLabel(String pkg) {
        if (pkg == null) return "桌面";
        if (pkg.contains("settings")) return "系统设置";
        if (pkg.equals("com.tencent.mm")) return "微信";
        if (pkg.contains("Alipay")) return "支付宝";
        if (pkg.contains("meituan")) return "美团";
        if (pkg.contains("autonavi")) return "高德地图";
        if (pkg.contains("kernelsu")) return "KernelSU";
        if (pkg.contains("launcher") || pkg.contains("home")) return "桌面";
        int idx = pkg.lastIndexOf('.');
        return idx >= 0 ? pkg.substring(idx + 1) : pkg;
    }
}
