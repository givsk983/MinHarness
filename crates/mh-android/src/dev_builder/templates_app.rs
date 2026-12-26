use super::{java_escape, xml_escape};

/// Generate a minimal, zero-dependency, pure-Android Java 8 starter project ready for `aapt2` + `ecj` + `d8`.
pub fn render_starter_project(
    app_name: &str,
    package_name: &str,
    min_sdk: u32,
    target_sdk: u32,
) -> Vec<(String, String)> {
    let pkg_path = package_name.replace('.', "/");
    let min_sdk = min_sdk.clamp(21, 37);
    let target_sdk = target_sdk.max(min_sdk).clamp(29, 37);
    let app_name_xml = xml_escape(app_name);
    let app_name_java = java_escape(app_name);

    let manifest = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="{pkg}"
    android:versionCode="1"
    android:versionName="1.0">

    <uses-sdk
        android:minSdkVersion="{min_sdk}"
        android:targetSdkVersion="{target_sdk}" />

    <application
        android:allowBackup="true"
        android:icon="@drawable/ic_launcher"
        android:label="@string/app_name"
        android:theme="@style/AppTheme">
        <activity
            android:name=".MainActivity"
            android:exported="true">
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity>
    </application>
</manifest>
"#,
        pkg = package_name,
        min_sdk = min_sdk,
        target_sdk = target_sdk
    );

    let strings_xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<resources>
    <string name="app_name">{}</string>
</resources>
"#,
        app_name_xml
    );

    let styles_xml = r##"<?xml version="1.0" encoding="utf-8"?>
<resources>
    <style name="AppTheme" parent="android:Theme.Material.Light.NoActionBar">
        <item name="android:statusBarColor">#F5F7FB</item>
        <item name="android:windowLightStatusBar">true</item>
    </style>
</resources>
"##
    .to_string();

    let ic_launcher = r##"<?xml version="1.0" encoding="utf-8"?>
<vector xmlns:android="http://schemas.android.com/apk/res/android"
    android:width="108dp"
    android:height="108dp"
    android:viewportWidth="108"
    android:viewportHeight="108">
    <path
        android:fillColor="#1A73E8"
        android:pathData="M0,0h108v108h-108z" />
    <path
        android:fillColor="#FFFFFF"
        android:pathData="M54,26 L78,76 L66,76 L54,50 L42,76 L30,76 Z" />
</vector>
"##
    .to_string();

    let main_activity = format!(
        r##"package {pkg};

import android.app.Activity;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Bundle;
import android.util.TypedValue;
import android.view.Gravity;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

public class MainActivity extends Activity {{
    private int clickCount = 0;

    private int dp(int v) {{
        return (int) TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP, v, getResources().getDisplayMetrics());
    }}

    private GradientDrawable roundedBox(int fillColor, int radiusDp) {{
        GradientDrawable d = new GradientDrawable();
        d.setColor(fillColor);
        d.setCornerRadius(dp(radiusDp));
        return d;
    }}

    @Override
    protected void onCreate(Bundle savedInstanceState) {{
        super.onCreate(savedInstanceState);

        ScrollView scroll = new ScrollView(this);
        scroll.setBackgroundColor(Color.parseColor("#F5F7FB"));
        scroll.setFillViewport(true);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(dp(20), dp(40), dp(20), dp(24));
        scroll.addView(root);

        TextView title = new TextView(this);
        title.setText("{app_name}");
        title.setTextSize(26);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        title.setTextColor(Color.parseColor("#111827"));
        root.addView(title);

        TextView subtitle = new TextView(this);
        subtitle.setText("Built natively on Android via MinHarness");
        subtitle.setTextSize(14);
        subtitle.setTextColor(Color.parseColor("#6B7280"));
        LinearLayout.LayoutParams subLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        subLp.topMargin = dp(6);
        subLp.bottomMargin = dp(20);
        root.addView(subtitle, subLp);

        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setBackground(roundedBox(Color.WHITE, 16));
        card.setPadding(dp(20), dp(20), dp(20), dp(20));
        root.addView(card);

        TextView status = new TextView(this);
        status.setText("Tap count: 0");
        status.setTextSize(18);
        status.setTypeface(Typeface.DEFAULT_BOLD);
        status.setTextColor(Color.parseColor("#1F2937"));
        card.addView(status);

        Button btn = new Button(this);
        btn.setText("Tap Me");
        btn.setTextColor(Color.WHITE);
        btn.setAllCaps(false);
        btn.setGravity(Gravity.CENTER);
        btn.setBackground(roundedBox(Color.parseColor("#1A73E8"), 12));
        LinearLayout.LayoutParams btnLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, dp(48));
        btnLp.topMargin = dp(16);
        card.addView(btn, btnLp);

        btn.setOnClickListener(v -> {{
            clickCount++;
            status.setText("Tap count: " + clickCount);
        }});

        setContentView(scroll);
    }}
}}
"##,
        pkg = package_name,
        app_name = app_name_java
    );

    vec![
        ("AndroidManifest.xml".to_string(), manifest),
        ("res/values/strings.xml".to_string(), strings_xml),
        ("res/values/styles.xml".to_string(), styles_xml),
        ("res/drawable/ic_launcher.xml".to_string(), ic_launcher),
        (format!("src/{}/MainActivity.java", pkg_path), main_activity),
    ]
}

/// Generate a zero-Gradle LSPosed / Xposed module project ready for on-device `aapt2` + `ecj` + `d8`.
/// Uses `xposed-api-82.jar` as a `compileOnly` bootclasspath/d8 lib so Xposed classes are never bundled into classes.dex.
pub fn render_lsposed_starter_project(
    app_name: &str,
    package_name: &str,
    description: Option<&str>,
    target_packages: &[String],
    min_sdk: u32,
    target_sdk: u32,
) -> Vec<(String, String)> {
    let pkg_path = package_name.replace('.', "/");
    let min_sdk = min_sdk.clamp(21, 37);
    let target_sdk = target_sdk.max(min_sdk).clamp(29, 37);
    let app_name_xml = xml_escape(app_name);
    let app_name_java = java_escape(app_name);
    let desc_raw = description
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Built natively on-device by MinHarness LSPosed Factory");
    let desc_xml = xml_escape(desc_raw);
    let desc_java = java_escape(desc_raw);

    let scope_meta = if target_packages.is_empty() {
        String::new()
    } else {
        "\n        <meta-data\n            android:name=\"xposedscope\"\n            android:resource=\"@array/xposed_scope\" />".to_string()
    };

    let manifest = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="{pkg}"
    android:versionCode="1"
    android:versionName="1.0">

    <uses-sdk
        android:minSdkVersion="{min_sdk}"
        android:targetSdkVersion="{target_sdk}" />

    <application
        android:allowBackup="true"
        android:icon="@drawable/ic_launcher"
        android:label="@string/app_name"
        android:theme="@style/AppTheme">
        <meta-data
            android:name="xposedmodule"
            android:value="true" />
        <meta-data
            android:name="xposeddescription"
            android:value="{desc_xml}" />
        <meta-data
            android:name="xposedminversion"
            android:value="82" />{scope_meta}
        <activity
            android:name=".MainActivity"
            android:exported="true">
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity>
    </application>
</manifest>
"#,
        pkg = package_name,
        min_sdk = min_sdk,
        target_sdk = target_sdk,
        desc_xml = desc_xml,
        scope_meta = scope_meta
    );

    let strings_xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<resources>
    <string name="app_name">{}</string>
</resources>
"#,
        app_name_xml
    );

    let styles_xml = r##"<?xml version="1.0" encoding="utf-8"?>
<resources>
    <style name="AppTheme" parent="android:Theme.Material.Light.NoActionBar">
        <item name="android:statusBarColor">#F5F7FB</item>
        <item name="android:windowLightStatusBar">true</item>
    </style>
</resources>
"##
    .to_string();

    let scope_items: String = target_packages
        .iter()
        .map(|p| format!("        <item>{}</item>", xml_escape(p.trim())))
        .collect::<Vec<_>>()
        .join("\n");
    let arrays_xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<resources>
    <string-array name="xposed_scope">
{}
    </string-array>
</resources>
"#,
        scope_items
    );

    let ic_launcher = r##"<?xml version="1.0" encoding="utf-8"?>
<vector xmlns:android="http://schemas.android.com/apk/res/android"
    android:width="108dp"
    android:height="108dp"
    android:viewportWidth="108"
    android:viewportHeight="108">
    <path
        android:fillColor="#6D28D9"
        android:pathData="M0,0h108v108h-108z" />
    <path
        android:fillColor="#FFFFFF"
        android:pathData="M34,30 L74,78 L62,78 L22,30 Z M62,30 L74,30 L34,78 L22,78 Z" />
</vector>
"##
    .to_string();

    let xposed_init = format!("{}.HookEntry\n", package_name);

    let primary_target = target_packages
        .first()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("com.android.settings");
    let scope_check = if target_packages.is_empty() {
        "if (lpparam == null || lpparam.packageName == null) return;".to_string()
    } else {
        let cond = target_packages
            .iter()
            .map(|p| format!("\"{}\".equals(lpparam.packageName)", java_escape(p.trim())))
            .collect::<Vec<_>>()
            .join(" || ");
        format!("if (lpparam == null || !({})) return;", cond)
    };
    let scope_display_str = if target_packages.is_empty() {
        "(any scoped app)".to_string()
    } else {
        target_packages.join(", ")
    };
    let scope_display_java = java_escape(&scope_display_str);

    let hook_entry = format!(
        r#"package {pkg};

import android.app.Activity;
import android.os.Bundle;
import de.robv.android.xposed.IXposedHookLoadPackage;
import de.robv.android.xposed.XC_MethodHook;
import de.robv.android.xposed.XposedBridge;
import de.robv.android.xposed.XposedHelpers;
import de.robv.android.xposed.callbacks.XC_LoadPackage;

public class HookEntry implements IXposedHookLoadPackage {{
    private static final String TAG = "[{app_name}] ";

    @Override
    public void handleLoadPackage(XC_LoadPackage.LoadPackageParam lpparam) throws Throwable {{
        {scope_check}
        XposedBridge.log(TAG + "Loaded into package: " + lpparam.packageName + " (process=" + lpparam.processName + ")");

        try {{
            XposedHelpers.findAndHookMethod(
                Activity.class,
                "onCreate",
                Bundle.class,
                new XC_MethodHook() {{
                    @Override
                    protected void afterHookedMethod(MethodHookParam param) {{
                        Activity act = (Activity) param.thisObject;
                        if (act != null) {{
                            XposedBridge.log(TAG + "Activity.onCreate -> " + act.getClass().getName());
                        }}
                    }}
                }}
            );
        }} catch (Throwable t) {{
            XposedBridge.log(TAG + "Hook error: " + t);
        }}
    }}
}}
"#,
        pkg = package_name,
        app_name = app_name_java,
        scope_check = scope_check
    );

    let main_activity = format!(
        r##"package {pkg};

import android.app.Activity;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Bundle;
import android.util.TypedValue;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

public class MainActivity extends Activity {{
    private int dp(int v) {{
        return (int) TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP, v, getResources().getDisplayMetrics());
    }}

    private GradientDrawable cardBg(int fillColor, int radiusDp) {{
        GradientDrawable d = new GradientDrawable();
        d.setColor(fillColor);
        d.setCornerRadius(dp(radiusDp));
        return d;
    }}

    @Override
    protected void onCreate(Bundle savedInstanceState) {{
        super.onCreate(savedInstanceState);

        ScrollView scroll = new ScrollView(this);
        scroll.setBackgroundColor(Color.parseColor("#0B0F17"));
        scroll.setFillViewport(true);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(dp(20), dp(42), dp(20), dp(24));
        scroll.addView(root);

        TextView title = new TextView(this);
        title.setText("{app_name}");
        title.setTextSize(24);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        title.setTextColor(Color.parseColor("#F8FAFC"));
        root.addView(title);

        TextView sub = new TextView(this);
        sub.setText("LSPosed Module · Built on-device by MinHarness");
        sub.setTextSize(13);
        sub.setTextColor(Color.parseColor("#A78BFA"));
        LinearLayout.LayoutParams subLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        subLp.topMargin = dp(6);
        subLp.bottomMargin = dp(18);
        root.addView(sub, subLp);

        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setBackground(cardBg(Color.parseColor("#141B2D"), 16));
        card.setPadding(dp(18), dp(18), dp(18), dp(18));
        root.addView(card);

        TextView info = new TextView(this);
        info.setText(
            "Description: {desc}\n\n" +
            "Package: {pkg}\n" +
            "Entry: {pkg}.HookEntry\n" +
            "Target Scope: {scope}\n" +
            "Primary Target: {primary}\n\n" +
            "How to activate:\n" +
            "1. Open LSPosed Manager -> Modules.\n" +
            "2. Enable this module and tick target app(s) in Scope.\n" +
            "3. Force-stop the target app and re-open it."
        );
        info.setTextSize(13.5f);
        info.setLineSpacing(0f, 1.35f);
        info.setTextColor(Color.parseColor("#E2E8F0"));
        card.addView(info);

        setContentView(scroll);
    }}
}}
"##,
        pkg = package_name,
        app_name = app_name_java,
        desc = desc_java,
        scope = scope_display_java,
        primary = java_escape(primary_target)
    );

    let mut files = vec![
        ("AndroidManifest.xml".to_string(), manifest),
        ("assets/xposed_init".to_string(), xposed_init),
        ("res/values/strings.xml".to_string(), strings_xml),
        ("res/values/styles.xml".to_string(), styles_xml),
        ("res/drawable/ic_launcher.xml".to_string(), ic_launcher),
        (format!("src/{}/HookEntry.java", pkg_path), hook_entry),
        (format!("src/{}/MainActivity.java", pkg_path), main_activity),
    ];
    if !target_packages.is_empty() {
        files.push(("res/values/arrays.xml".to_string(), arrays_xml));
    }
    files
}
