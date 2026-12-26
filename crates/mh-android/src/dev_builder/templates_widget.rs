use super::{java_escape, xml_escape};

/// Generate a zero-dependency pure-Android Java 8 home-screen widget project (`AppWidgetProvider` + `RemoteViews`).
pub fn render_widget_starter_project(
    app_name: &str,
    package_name: &str,
    description: Option<&str>,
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
        .unwrap_or("桌面实时小组件 · Built natively on Android via MinHarness");
    let desc_xml = xml_escape(desc_raw);
    let desc_java = java_escape(desc_raw);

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

        <receiver
            android:name=".StatusWidgetProvider"
            android:exported="true">
            <intent-filter>
                <action android:name="android.appwidget.action.APPWIDGET_UPDATE" />
            </intent-filter>
            <meta-data
                android:name="android.appwidget.provider"
                android:resource="@xml/widget_info" />
        </receiver>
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
    <string name="app_name">{app_name_xml}</string>
    <string name="widget_description">{desc_xml}</string>
</resources>
"#,
        app_name_xml = app_name_xml,
        desc_xml = desc_xml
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
        android:fillColor="#0F766E"
        android:pathData="M0,0h108v108h-108z" />
    <path
        android:fillColor="#FFFFFF"
        android:pathData="M24,24h60v26h-60z M24,58h26v26h-26z M58,58h26v26h-26z" />
</vector>
"##
    .to_string();

    let widget_bg = r##"<?xml version="1.0" encoding="utf-8"?>
<shape xmlns:android="http://schemas.android.com/apk/res/android"
    android:shape="rectangle">
    <solid android:color="#141923" />
    <corners android:radius="18dp" />
    <stroke
        android:width="1dp"
        android:color="#2A3447" />
</shape>
"##
    .to_string();

    let widget_btn_bg = r##"<?xml version="1.0" encoding="utf-8"?>
<shape xmlns:android="http://schemas.android.com/apk/res/android"
    android:shape="rectangle">
    <solid android:color="#2563EB" />
    <corners android:radius="99dp" />
</shape>
"##
    .to_string();

    let widget_layout = r##"<?xml version="1.0" encoding="utf-8"?>
<LinearLayout xmlns:android="http://schemas.android.com/apk/res/android"
    android:id="@+id/widget_root"
    android:layout_width="match_parent"
    android:layout_height="match_parent"
    android:background="@drawable/widget_bg"
    android:orientation="vertical"
    android:padding="14dp">

    <LinearLayout
        android:layout_width="match_parent"
        android:layout_height="wrap_content"
        android:gravity="center_vertical"
        android:orientation="horizontal">

        <TextView
            android:id="@+id/widget_title"
            android:layout_width="0dp"
            android:layout_height="wrap_content"
            android:layout_weight="1"
            android:ellipsize="end"
            android:maxLines="1"
            android:text="@string/app_name"
            android:textColor="#F8FAFC"
            android:textSize="15sp"
            android:textStyle="bold" />

        <TextView
            android:id="@+id/widget_refresh_btn"
            android:layout_width="wrap_content"
            android:layout_height="wrap_content"
            android:layout_marginStart="8dp"
            android:background="@drawable/widget_btn_bg"
            android:paddingStart="10dp"
            android:paddingTop="4dp"
            android:paddingEnd="10dp"
            android:paddingBottom="4dp"
            android:text="刷新"
            android:textColor="#FFFFFF"
            android:textSize="11sp"
            android:textStyle="bold" />
    </LinearLayout>

    <TextView
        android:id="@+id/widget_subtitle"
        android:layout_width="match_parent"
        android:layout_height="wrap_content"
        android:layout_marginTop="6dp"
        android:ellipsize="end"
        android:maxLines="2"
        android:text="@string/widget_description"
        android:textColor="#94A3B8"
        android:textSize="12sp" />

    <TextView
        android:id="@+id/widget_status"
        android:layout_width="match_parent"
        android:layout_height="wrap_content"
        android:layout_marginTop="8dp"
        android:ellipsize="end"
        android:maxLines="1"
        android:text="电量 -- · 刷新 0 次"
        android:textColor="#38BDF8"
        android:textSize="13sp"
        android:textStyle="bold" />

    <TextView
        android:id="@+id/widget_updated_at"
        android:layout_width="match_parent"
        android:layout_height="wrap_content"
        android:layout_marginTop="6dp"
        android:ellipsize="end"
        android:maxLines="1"
        android:text="--:--:-- · 点击卡片配置"
        android:textColor="#64748B"
        android:textSize="11sp" />
</LinearLayout>
"##
    .to_string();

    let widget_info = r#"<?xml version="1.0" encoding="utf-8"?>
<appwidget-provider xmlns:android="http://schemas.android.com/apk/res/android"
    android:initialLayout="@layout/widget_layout"
    android:minWidth="180dp"
    android:minHeight="110dp"
    android:resizeMode="horizontal|vertical"
    android:updatePeriodMillis="1800000"
    android:widgetCategory="home_screen" />
"#
    .to_string();

    let widget_provider = format!(
        r#"package {pkg};

import android.app.PendingIntent;
import android.appwidget.AppWidgetManager;
import android.appwidget.AppWidgetProvider;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.SharedPreferences;
import android.os.BatteryManager;
import android.os.Build;
import android.widget.RemoteViews;
import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.Locale;

public class StatusWidgetProvider extends AppWidgetProvider {{
    public static final String PREFS_NAME = "widget_prefs";
    public static final String KEY_TITLE = "widget_title";
    public static final String KEY_NOTE = "widget_note";
    public static final String KEY_REFRESH_COUNT = "refresh_count";
    public static final String ACTION_REFRESH = "{pkg}.ACTION_WIDGET_REFRESH";

    @Override
    public void onUpdate(Context context, AppWidgetManager appWidgetManager, int[] appWidgetIds) {{
        if (appWidgetIds == null) return;
        for (int i = 0; i < appWidgetIds.length; i++) {{
            updateAppWidget(context, appWidgetManager, appWidgetIds[i]);
        }}
    }}

    @Override
    public void onReceive(Context context, Intent intent) {{
        super.onReceive(context, intent);
        if (intent == null || !ACTION_REFRESH.equals(intent.getAction())) {{
            return;
        }}
        SharedPreferences prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
        int count = prefs.getInt(KEY_REFRESH_COUNT, 0) + 1;
        prefs.edit().putInt(KEY_REFRESH_COUNT, count).apply();

        int widgetId = intent.getIntExtra(
            AppWidgetManager.EXTRA_APPWIDGET_ID,
            AppWidgetManager.INVALID_APPWIDGET_ID
        );
        if (widgetId != AppWidgetManager.INVALID_APPWIDGET_ID) {{
            AppWidgetManager mgr = AppWidgetManager.getInstance(context);
            updateAppWidget(context, mgr, widgetId);
        }} else {{
            updateAllWidgets(context);
        }}
    }}

    public static void updateAllWidgets(Context context) {{
        AppWidgetManager mgr = AppWidgetManager.getInstance(context);
        ComponentName cn = new ComponentName(context, StatusWidgetProvider.class);
        int[] ids = mgr.getAppWidgetIds(cn);
        if (ids == null) return;
        for (int i = 0; i < ids.length; i++) {{
            updateAppWidget(context, mgr, ids[i]);
        }}
    }}

    public static void updateAppWidget(Context context, AppWidgetManager mgr, int appWidgetId) {{
        SharedPreferences prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
        String defaultTitle = "{app_name}";
        String defaultNote = "{desc}";
        String title = prefs.getString(KEY_TITLE, defaultTitle);
        String note = prefs.getString(KEY_NOTE, defaultNote);
        if (title == null || title.trim().isEmpty()) title = defaultTitle;
        if (note == null || note.trim().isEmpty()) note = defaultNote;
        int count = prefs.getInt(KEY_REFRESH_COUNT, 0);

        String batteryText = readBatterySummary(context);
        String nowText = new SimpleDateFormat("HH:mm:ss", Locale.getDefault()).format(new Date());

        RemoteViews views = new RemoteViews(context.getPackageName(), R.layout.widget_layout);
        views.setTextViewText(R.id.widget_title, title);
        views.setTextViewText(R.id.widget_subtitle, note);
        views.setTextViewText(R.id.widget_status, batteryText + " · 刷新 " + count + " 次");
        views.setTextViewText(R.id.widget_updated_at, nowText + " · 点击卡片配置");

        int piFlags = PendingIntent.FLAG_UPDATE_CURRENT
            | (Build.VERSION.SDK_INT >= 23 ? PendingIntent.FLAG_IMMUTABLE : 0);

        Intent refreshIntent = new Intent(context, StatusWidgetProvider.class);
        refreshIntent.setAction(ACTION_REFRESH);
        refreshIntent.putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, appWidgetId);
        PendingIntent refreshPi = PendingIntent.getBroadcast(
            context,
            appWidgetId * 2 + 1,
            refreshIntent,
            piFlags
        );
        views.setOnClickPendingIntent(R.id.widget_refresh_btn, refreshPi);

        Intent openIntent = new Intent(context, MainActivity.class);
        openIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TOP);
        openIntent.putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, appWidgetId);
        PendingIntent openPi = PendingIntent.getActivity(
            context,
            appWidgetId * 2,
            openIntent,
            piFlags
        );
        views.setOnClickPendingIntent(R.id.widget_root, openPi);

        mgr.updateAppWidget(appWidgetId, views);
    }}

    public static String readBatterySummary(Context context) {{
        try {{
            Context appCtx = context.getApplicationContext();
            if (appCtx == null) appCtx = context;
            Intent bat = appCtx.registerReceiver(null, new IntentFilter(Intent.ACTION_BATTERY_CHANGED));
            if (bat == null) return "电量未知";
            int level = bat.getIntExtra(BatteryManager.EXTRA_LEVEL, -1);
            int scale = bat.getIntExtra(BatteryManager.EXTRA_SCALE, 100);
            int status = bat.getIntExtra(BatteryManager.EXTRA_STATUS, -1);
            boolean charging = status == BatteryManager.BATTERY_STATUS_CHARGING
                || status == BatteryManager.BATTERY_STATUS_FULL;
            if (level >= 0 && scale > 0) {{
                int pct = Math.round((level * 100f) / scale);
                return "电量 " + pct + "%" + (charging ? " (充电中)" : "");
            }}
            return "电量未知";
        }} catch (Throwable t) {{
            return "电量未知";
        }}
    }}
}}
"#,
        pkg = package_name,
        app_name = app_name_java,
        desc = desc_java
    );

    let main_activity = format!(
        r##"package {pkg};

import android.app.Activity;
import android.appwidget.AppWidgetManager;
import android.content.ComponentName;
import android.content.Intent;
import android.content.SharedPreferences;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Build;
import android.os.Bundle;
import android.util.TypedValue;
import android.view.Gravity;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;

public class MainActivity extends Activity {{
    private int configWidgetId = AppWidgetManager.INVALID_APPWIDGET_ID;
    private boolean isConfigureLaunch = false;
    private EditText titleInput;
    private EditText noteInput;
    private TextView previewTv;

    private int dp(int v) {{
        return (int) TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP, v, getResources().getDisplayMetrics());
    }}

    private GradientDrawable roundedBox(int fillColor, int strokeColor, int radiusDp) {{
        GradientDrawable d = new GradientDrawable();
        d.setColor(fillColor);
        d.setCornerRadius(dp(radiusDp));
        if (strokeColor != 0) {{
            d.setStroke(dp(1), strokeColor);
        }}
        return d;
    }}

    @Override
    protected void onCreate(Bundle savedInstanceState) {{
        super.onCreate(savedInstanceState);

        Intent launch = getIntent();
        if (launch != null) {{
            configWidgetId = launch.getIntExtra(
                AppWidgetManager.EXTRA_APPWIDGET_ID,
                AppWidgetManager.INVALID_APPWIDGET_ID
            );
            isConfigureLaunch = AppWidgetManager.ACTION_APPWIDGET_CONFIGURE.equals(launch.getAction());
            if (isConfigureLaunch) {{
                setResult(RESULT_CANCELED);
            }}
        }}

        SharedPreferences prefs = getSharedPreferences(StatusWidgetProvider.PREFS_NAME, MODE_PRIVATE);
        String savedTitle = prefs.getString(StatusWidgetProvider.KEY_TITLE, "{app_name}");
        String savedNote = prefs.getString(StatusWidgetProvider.KEY_NOTE, "{desc}");

        ScrollView scroll = new ScrollView(this);
        scroll.setBackgroundColor(Color.parseColor("#F5F7FB"));
        scroll.setFillViewport(true);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(dp(20), dp(40), dp(20), dp(24));
        scroll.addView(root);

        TextView header = new TextView(this);
        header.setText("{app_name}");
        header.setTextSize(24);
        header.setTypeface(Typeface.DEFAULT_BOLD);
        header.setTextColor(Color.parseColor("#111827"));
        root.addView(header);

        TextView sub = new TextView(this);
        sub.setText("桌面小组件配置 · Built natively via MinHarness");
        sub.setTextSize(13);
        sub.setTextColor(Color.parseColor("#6B7280"));
        LinearLayout.LayoutParams subLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        subLp.topMargin = dp(6);
        subLp.bottomMargin = dp(18);
        root.addView(sub, subLp);

        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setBackground(roundedBox(Color.WHITE, Color.parseColor("#E5E7EB"), 16));
        card.setPadding(dp(18), dp(18), dp(18), dp(18));
        root.addView(card);

        TextView titleLabel = new TextView(this);
        titleLabel.setText("小组件标题");
        titleLabel.setTextSize(13);
        titleLabel.setTextColor(Color.parseColor("#374151"));
        titleLabel.setTypeface(Typeface.DEFAULT_BOLD);
        card.addView(titleLabel);

        titleInput = new EditText(this);
        titleInput.setText(savedTitle);
        titleInput.setSingleLine(true);
        titleInput.setTextSize(15);
        titleInput.setTextColor(Color.parseColor("#111827"));
        titleInput.setBackground(roundedBox(Color.parseColor("#F9FAFB"), Color.parseColor("#D1D5DB"), 10));
        titleInput.setPadding(dp(12), dp(10), dp(12), dp(10));
        LinearLayout.LayoutParams tiLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        tiLp.topMargin = dp(6);
        tiLp.bottomMargin = dp(14);
        card.addView(titleInput, tiLp);

        TextView noteLabel = new TextView(this);
        noteLabel.setText("自定义副标题 / 备忘文本");
        noteLabel.setTextSize(13);
        noteLabel.setTextColor(Color.parseColor("#374151"));
        noteLabel.setTypeface(Typeface.DEFAULT_BOLD);
        card.addView(noteLabel);

        noteInput = new EditText(this);
        noteInput.setText(savedNote);
        noteInput.setMinLines(2);
        noteInput.setMaxLines(4);
        noteInput.setTextSize(14);
        noteInput.setTextColor(Color.parseColor("#111827"));
        noteInput.setGravity(Gravity.TOP | Gravity.START);
        noteInput.setBackground(roundedBox(Color.parseColor("#F9FAFB"), Color.parseColor("#D1D5DB"), 10));
        noteInput.setPadding(dp(12), dp(10), dp(12), dp(10));
        LinearLayout.LayoutParams niLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        niLp.topMargin = dp(6);
        niLp.bottomMargin = dp(16);
        card.addView(noteInput, niLp);

        Button saveBtn = new Button(this);
        saveBtn.setText("保存并刷新桌面小组件");
        saveBtn.setTextColor(Color.WHITE);
        saveBtn.setAllCaps(false);
        saveBtn.setBackground(roundedBox(Color.parseColor("#2563EB"), 0, 12));
        LinearLayout.LayoutParams btnLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, dp(46));
        card.addView(saveBtn, btnLp);
        saveBtn.setOnClickListener(v -> saveAndRefresh());

        if (Build.VERSION.SDK_INT >= 26) {{
            Button pinBtn = new Button(this);
            pinBtn.setText("一键添加到桌面");
            pinBtn.setTextColor(Color.parseColor("#0F766E"));
            pinBtn.setAllCaps(false);
            pinBtn.setBackground(roundedBox(Color.parseColor("#ECFDF5"), Color.parseColor("#99F6E4"), 12));
            LinearLayout.LayoutParams pinLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, dp(46));
            pinLp.topMargin = dp(10);
            card.addView(pinBtn, pinLp);
            pinBtn.setOnClickListener(v -> requestPinWidget());
        }}

        previewTv = new TextView(this);
        previewTv.setTextSize(13);
        previewTv.setLineSpacing(0f, 1.4f);
        previewTv.setTextColor(Color.parseColor("#E2E8F0"));
        previewTv.setBackground(roundedBox(Color.parseColor("#141923"), Color.parseColor("#2A3447"), 14));
        previewTv.setPadding(dp(16), dp(14), dp(16), dp(14));
        LinearLayout.LayoutParams pLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        pLp.topMargin = dp(16);
        root.addView(previewTv, pLp);

        refreshPreview(savedTitle, savedNote);
        setContentView(scroll);
    }}

    private void saveAndRefresh() {{
        String title = titleInput.getText() != null ? titleInput.getText().toString().trim() : "";
        String note = noteInput.getText() != null ? noteInput.getText().toString().trim() : "";
        if (title.isEmpty()) title = "{app_name}";
        if (note.isEmpty()) note = "{desc}";

        SharedPreferences prefs = getSharedPreferences(StatusWidgetProvider.PREFS_NAME, MODE_PRIVATE);
        prefs.edit()
            .putString(StatusWidgetProvider.KEY_TITLE, title)
            .putString(StatusWidgetProvider.KEY_NOTE, note)
            .apply();

        StatusWidgetProvider.updateAllWidgets(this);
        refreshPreview(title, note);
        Toast.makeText(this, "已保存并刷新桌面小组件", Toast.LENGTH_SHORT).show();

        if (isConfigureLaunch && configWidgetId != AppWidgetManager.INVALID_APPWIDGET_ID) {{
            Intent result = new Intent();
            result.putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, configWidgetId);
            setResult(RESULT_OK, result);
            finish();
        }}
    }}

    private void requestPinWidget() {{
        if (Build.VERSION.SDK_INT < 26) {{
            Toast.makeText(this, "请长按桌面空白处 -> 小组件手动添加", Toast.LENGTH_LONG).show();
            return;
        }}
        try {{
            AppWidgetManager mgr = getSystemService(AppWidgetManager.class);
            if (mgr != null && mgr.isRequestPinAppWidgetSupported()) {{
                ComponentName provider = new ComponentName(this, StatusWidgetProvider.class);
                mgr.requestPinAppWidget(provider, null, null);
                Toast.makeText(this, "请在系统弹窗中确认添加到桌面", Toast.LENGTH_SHORT).show();
            }} else {{
                Toast.makeText(this, "当前桌面不支持一键固定，请长按桌面 -> 小组件添加", Toast.LENGTH_LONG).show();
            }}
        }} catch (Throwable t) {{
            Toast.makeText(this, "请长按桌面 -> 小组件手动添加: " + t.getMessage(), Toast.LENGTH_LONG).show();
        }}
    }}

    private void refreshPreview(String title, String note) {{
        SharedPreferences prefs = getSharedPreferences(StatusWidgetProvider.PREFS_NAME, MODE_PRIVATE);
        int count = prefs.getInt(StatusWidgetProvider.KEY_REFRESH_COUNT, 0);
        String battery = StatusWidgetProvider.readBatterySummary(this);
        previewTv.setText(
            "桌面预览\n"
            + "标题: " + title + "\n"
            + "备忘: " + note + "\n"
            + "状态: " + battery + " · 刷新 " + count + " 次"
        );
    }}
}}
"##,
        pkg = package_name,
        app_name = app_name_java,
        desc = desc_java
    );

    vec![
        ("AndroidManifest.xml".to_string(), manifest),
        ("res/values/strings.xml".to_string(), strings_xml),
        ("res/values/styles.xml".to_string(), styles_xml),
        ("res/drawable/ic_launcher.xml".to_string(), ic_launcher),
        ("res/drawable/widget_bg.xml".to_string(), widget_bg),
        ("res/drawable/widget_btn_bg.xml".to_string(), widget_btn_bg),
        ("res/layout/widget_layout.xml".to_string(), widget_layout),
        ("res/xml/widget_info.xml".to_string(), widget_info),
        (
            format!("src/{}/StatusWidgetProvider.java", pkg_path),
            widget_provider,
        ),
        (format!("src/{}/MainActivity.java", pkg_path), main_activity),
    ]
}

/// Generate a zero-dependency pure-Android Java 8 personal micro-tool project (card UI + HTTP GET probe + local status).
pub fn render_micro_tool_starter_project(
    app_name: &str,
    package_name: &str,
    description: Option<&str>,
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
        .unwrap_or("个人快捷工具 · Built natively on Android via MinHarness");
    let desc_java = java_escape(desc_raw);

    let manifest = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="{pkg}"
    android:versionCode="1"
    android:versionName="1.0">

    <uses-sdk
        android:minSdkVersion="{min_sdk}"
        android:targetSdkVersion="{target_sdk}" />

    <uses-permission android:name="android.permission.INTERNET" />
    <uses-permission android:name="android.permission.ACCESS_NETWORK_STATE" />

    <application
        android:allowBackup="true"
        android:icon="@drawable/ic_launcher"
        android:label="@string/app_name"
        android:theme="@style/AppTheme"
        android:usesCleartextTraffic="true">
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
        android:fillColor="#059669"
        android:pathData="M0,0h108v108h-108z" />
    <path
        android:fillColor="#FFFFFF"
        android:pathData="M56,22 L32,58 L50,58 L46,86 L76,48 L56,48 Z" />
</vector>
"##
    .to_string();

    let tool_runner = format!(
        r#"package {pkg};

import android.app.ActivityManager;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.BatteryManager;
import android.os.Build;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.Locale;

final class QuickToolRunner {{
    private QuickToolRunner() {{}}

    static final class ProbeResult {{
        final boolean ok;
        final int statusCode;
        final long latencyMs;
        final String summary;
        final String body;

        ProbeResult(boolean ok, int statusCode, long latencyMs, String summary, String body) {{
            this.ok = ok;
            this.statusCode = statusCode;
            this.latencyMs = latencyMs;
            this.summary = summary;
            this.body = body;
        }}
    }}

    static String readLocalDeviceStatus(Context ctx) {{
        String battery = readBattery(ctx);
        String memory = readMemory(ctx);
        String network = readNetwork(ctx);
        String model = (Build.MANUFACTURER != null ? Build.MANUFACTURER : "") + " "
            + (Build.MODEL != null ? Build.MODEL : "Android");
        String ts = new SimpleDateFormat("yyyy-MM-dd HH:mm:ss", Locale.getDefault()).format(new Date());
        return "时间: " + ts + "\n"
            + "设备: " + model.trim() + " (Android " + Build.VERSION.RELEASE + " / SDK " + Build.VERSION.SDK_INT + ")\n"
            + "电量: " + battery + "\n"
            + "内存: " + memory + "\n"
            + "网络: " + network;
    }}

    private static String readBattery(Context ctx) {{
        try {{
            Context appCtx = ctx.getApplicationContext();
            if (appCtx == null) appCtx = ctx;
            Intent bat = appCtx.registerReceiver(null, new IntentFilter(Intent.ACTION_BATTERY_CHANGED));
            if (bat == null) return "未知";
            int level = bat.getIntExtra(BatteryManager.EXTRA_LEVEL, -1);
            int scale = bat.getIntExtra(BatteryManager.EXTRA_SCALE, 100);
            int status = bat.getIntExtra(BatteryManager.EXTRA_STATUS, -1);
            boolean charging = status == BatteryManager.BATTERY_STATUS_CHARGING
                || status == BatteryManager.BATTERY_STATUS_FULL;
            if (level >= 0 && scale > 0) {{
                int pct = Math.round((level * 100f) / scale);
                return pct + "%" + (charging ? " (充电中)" : "");
            }}
            return "未知";
        }} catch (Throwable t) {{
            return "读取失败";
        }}
    }}

    private static String readMemory(Context ctx) {{
        try {{
            ActivityManager am = (ActivityManager) ctx.getSystemService(Context.ACTIVITY_SERVICE);
            if (am == null) return "未知";
            ActivityManager.MemoryInfo mi = new ActivityManager.MemoryInfo();
            am.getMemoryInfo(mi);
            long availMb = mi.availMem / (1024L * 1024L);
            long totalMb = mi.totalMem / (1024L * 1024L);
            return "可用 " + availMb + " MB / 共 " + totalMb + " MB";
        }} catch (Throwable t) {{
            return "读取失败";
        }}
    }}

    private static String readNetwork(Context ctx) {{
        try {{
            ConnectivityManager cm = (ConnectivityManager) ctx.getSystemService(Context.CONNECTIVITY_SERVICE);
            if (cm == null) return "未知";
            if (Build.VERSION.SDK_INT >= 23) {{
                Network net = cm.getActiveNetwork();
                if (net == null) return "离线";
                NetworkCapabilities caps = cm.getNetworkCapabilities(net);
                if (caps == null) return "离线";
                if (caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) return "Wi-Fi";
                if (caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) return "蜂窝网络";
                if (caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)) return "以太网";
                return "已连接";
            }}
            return "已初始化";
        }} catch (Throwable t) {{
            return "读取失败";
        }}
    }}

    static ProbeResult httpGet(String rawUrl, int timeoutMs) {{
        String urlStr = rawUrl == null ? "" : rawUrl.trim();
        String lower = urlStr.toLowerCase(Locale.US);
        if (urlStr.isEmpty() || (!lower.startsWith("http://") && !lower.startsWith("https://"))) {{
            return new ProbeResult(false, 0, 0L, "URL 必须以 http:// 或 https:// 开头", "");
        }}
        long startMs = System.currentTimeMillis();
        HttpURLConnection conn = null;
        try {{
            URL url = new URL(urlStr);
            conn = (HttpURLConnection) url.openConnection();
            conn.setRequestMethod("GET");
            conn.setConnectTimeout(timeoutMs);
            conn.setReadTimeout(timeoutMs);
            conn.setRequestProperty("User-Agent", "MinHarness-MicroTool/1.0");

            int code = conn.getResponseCode();
            InputStream stream = (code >= 200 && code < 400)
                ? conn.getInputStream()
                : conn.getErrorStream();
            String body = readSnippet(stream, 2048);
            long elapsed = System.currentTimeMillis() - startMs;
            boolean ok = code >= 200 && code < 400;
            String summary = "HTTP " + code + " · " + elapsed + "ms";
            return new ProbeResult(ok, code, elapsed, summary, body);
        }} catch (Throwable t) {{
            long elapsed = System.currentTimeMillis() - startMs;
            String msg = t.getMessage() != null ? t.getMessage() : t.getClass().getSimpleName();
            return new ProbeResult(false, 0, elapsed, "请求失败 · " + elapsed + "ms: " + msg, "");
        }} finally {{
            if (conn != null) {{
                conn.disconnect();
            }}
        }}
    }}

    private static String readSnippet(InputStream stream, int maxChars) {{
        if (stream == null) return "";
        InputStreamReader reader = null;
        try {{
            reader = new InputStreamReader(stream, StandardCharsets.UTF_8);
            StringBuilder sb = new StringBuilder();
            char[] buf = new char[512];
            int n;
            while (sb.length() < maxChars && (n = reader.read(buf, 0, Math.min(buf.length, maxChars - sb.length()))) != -1) {{
                sb.append(buf, 0, n);
            }}
            return sb.toString();
        }} catch (Throwable t) {{
            return "";
        }} finally {{
            if (reader != null) {{
                try {{
                    reader.close();
                }} catch (Throwable ignored) {{
                }}
            }}
        }}
    }}
}}
"#,
        pkg = package_name
    );

    let main_activity = format!(
        r##"package {pkg};

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.util.TypedValue;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;
import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Date;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public class MainActivity extends Activity {{
    private static final String PREFS_NAME = "micro_tool_prefs";
    private static final String KEY_LAST_URL = "last_probe_url";
    private static final String DEFAULT_URL = "https://httpbin.org/get";

    private final ExecutorService executor = Executors.newSingleThreadExecutor();
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final List<String> history = new ArrayList<String>();

    private TextView statusTv;
    private EditText urlInput;
    private TextView probeResultTv;
    private TextView historyTv;
    private String lastProbeText = "";

    private int dp(int v) {{
        return (int) TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP, v, getResources().getDisplayMetrics());
    }}

    private GradientDrawable roundedBox(int fillColor, int strokeColor, int radiusDp) {{
        GradientDrawable d = new GradientDrawable();
        d.setColor(fillColor);
        d.setCornerRadius(dp(radiusDp));
        if (strokeColor != 0) {{
            d.setStroke(dp(1), strokeColor);
        }}
        return d;
    }}

    @Override
    protected void onCreate(Bundle savedInstanceState) {{
        super.onCreate(savedInstanceState);

        SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
        String savedUrl = prefs.getString(KEY_LAST_URL, DEFAULT_URL);

        ScrollView scroll = new ScrollView(this);
        scroll.setBackgroundColor(Color.parseColor("#F5F7FB"));
        scroll.setFillViewport(true);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(dp(18), dp(38), dp(18), dp(24));
        scroll.addView(root);

        TextView title = new TextView(this);
        title.setText("{app_name}");
        title.setTextSize(24);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        title.setTextColor(Color.parseColor("#111827"));
        root.addView(title);

        TextView subtitle = new TextView(this);
        subtitle.setText("{desc}");
        subtitle.setTextSize(13);
        subtitle.setTextColor(Color.parseColor("#6B7280"));
        LinearLayout.LayoutParams subLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        subLp.topMargin = dp(4);
        subLp.bottomMargin = dp(16);
        root.addView(subtitle, subLp);

        // Card 1: Local device status
        LinearLayout statusCard = makeCard();
        root.addView(statusCard);
        statusCard.addView(makeCardTitle("本机状态速览"));

        statusTv = makeMonoPanel();
        LinearLayout.LayoutParams stLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        stLp.topMargin = dp(10);
        stLp.bottomMargin = dp(10);
        statusCard.addView(statusTv, stLp);

        LinearLayout statusBtns = new LinearLayout(this);
        statusBtns.setOrientation(LinearLayout.HORIZONTAL);
        Button refreshStatusBtn = makeButton("刷新状态", "#059669", "#FFFFFF");
        refreshStatusBtn.setOnClickListener(v -> refreshLocalStatus(true));
        statusBtns.addView(refreshStatusBtn, new LinearLayout.LayoutParams(0, dp(42), 1f));

        Button copyStatusBtn = makeButton("复制", "#E5E7EB", "#1F2937");
        copyStatusBtn.setOnClickListener(v -> copyText("本机状态", statusTv.getText().toString()));
        LinearLayout.LayoutParams csLp = new LinearLayout.LayoutParams(0, dp(42), 0.7f);
        csLp.leftMargin = dp(8);
        statusBtns.addView(copyStatusBtn, csLp);
        statusCard.addView(statusBtns);

        // Card 2: One-tap HTTP GET probe
        LinearLayout probeCard = makeCard();
        LinearLayout.LayoutParams pcLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        pcLp.topMargin = dp(14);
        root.addView(probeCard, pcLp);
        probeCard.addView(makeCardTitle("一键 HTTP 探测"));

        urlInput = new EditText(this);
        urlInput.setText(savedUrl);
        urlInput.setHint("输入 http:// 或 https:// 地址");
        urlInput.setSingleLine(true);
        urlInput.setTextSize(13.5f);
        urlInput.setTextColor(Color.parseColor("#111827"));
        urlInput.setBackground(roundedBox(Color.parseColor("#F9FAFB"), Color.parseColor("#D1D5DB"), 10));
        urlInput.setPadding(dp(12), dp(9), dp(12), dp(9));
        LinearLayout.LayoutParams uiLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        uiLp.topMargin = dp(10);
        uiLp.bottomMargin = dp(10);
        probeCard.addView(urlInput, uiLp);

        LinearLayout probeBtns = new LinearLayout(this);
        probeBtns.setOrientation(LinearLayout.HORIZONTAL);
        Button probeBtn = makeButton("发起 GET 探测", "#2563EB", "#FFFFFF");
        probeBtn.setOnClickListener(v -> runHttpProbe());
        probeBtns.addView(probeBtn, new LinearLayout.LayoutParams(0, dp(42), 1f));

        Button copyProbeBtn = makeButton("复制结果", "#E5E7EB", "#1F2937");
        copyProbeBtn.setOnClickListener(v -> copyText("HTTP 探测结果", lastProbeText));
        LinearLayout.LayoutParams cpLp = new LinearLayout.LayoutParams(0, dp(42), 0.7f);
        cpLp.leftMargin = dp(8);
        probeBtns.addView(copyProbeBtn, cpLp);
        probeCard.addView(probeBtns);

        probeResultTv = makeMonoPanel();
        probeResultTv.setText("点击「发起 GET 探测」测试目标接口或内网服务。");
        LinearLayout.LayoutParams prLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        prLp.topMargin = dp(10);
        probeCard.addView(probeResultTv, prLp);

        // Card 3: Recent execution log
        LinearLayout logCard = makeCard();
        LinearLayout.LayoutParams lcLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        lcLp.topMargin = dp(14);
        root.addView(logCard, lcLp);

        LinearLayout logHeader = new LinearLayout(this);
        logHeader.setOrientation(LinearLayout.HORIZONTAL);
        logHeader.setGravity(android.view.Gravity.CENTER_VERTICAL);
        TextView logTitle = makeCardTitle("最近执行记录");
        logHeader.addView(logTitle, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        Button clearBtn = makeButton("清空", "#F3F4F6", "#374151");
        clearBtn.setOnClickListener(v -> {{
            history.clear();
            renderHistory();
        }});
        logHeader.addView(clearBtn, new LinearLayout.LayoutParams(dp(72), dp(34)));
        logCard.addView(logHeader);

        historyTv = makeMonoPanel();
        historyTv.setText("暂无记录");
        LinearLayout.LayoutParams htLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        htLp.topMargin = dp(10);
        logCard.addView(historyTv, htLp);

        refreshLocalStatus(false);
        setContentView(scroll);
    }}

    @Override
    protected void onDestroy() {{
        executor.shutdownNow();
        super.onDestroy();
    }}

    private LinearLayout makeCard() {{
        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setBackground(roundedBox(Color.WHITE, Color.parseColor("#E5E7EB"), 16));
        card.setPadding(dp(16), dp(16), dp(16), dp(16));
        return card;
    }}

    private TextView makeCardTitle(String text) {{
        TextView tv = new TextView(this);
        tv.setText(text);
        tv.setTextSize(15);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        tv.setTextColor(Color.parseColor("#111827"));
        return tv;
    }}

    private TextView makeMonoPanel() {{
        TextView tv = new TextView(this);
        tv.setTextSize(12);
        tv.setLineSpacing(0f, 1.35f);
        tv.setTypeface(Typeface.MONOSPACE);
        tv.setTextColor(Color.parseColor("#1F2937"));
        tv.setBackground(roundedBox(Color.parseColor("#F3F4F6"), Color.parseColor("#E5E7EB"), 10));
        tv.setPadding(dp(12), dp(10), dp(12), dp(10));
        return tv;
    }}

    private Button makeButton(String label, String bgHex, String textHex) {{
        Button btn = new Button(this);
        btn.setText(label);
        btn.setAllCaps(false);
        btn.setTextSize(13);
        btn.setTextColor(Color.parseColor(textHex));
        btn.setBackground(roundedBox(Color.parseColor(bgHex), 0, 10));
        return btn;
    }}

    private void refreshLocalStatus(boolean recordHistory) {{
        String text = QuickToolRunner.readLocalDeviceStatus(this);
        statusTv.setText(text);
        if (recordHistory) {{
            appendHistory("刷新本机状态");
        }}
    }}

    private void runHttpProbe() {{
        final String url = urlInput.getText() != null ? urlInput.getText().toString().trim() : "";
        getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit().putString(KEY_LAST_URL, url).apply();
        probeResultTv.setText("正在请求 " + url + " ...");
        executor.execute(() -> {{
            final QuickToolRunner.ProbeResult res = QuickToolRunner.httpGet(url, 5000);
            final String display = res.summary
                + (res.body != null && !res.body.isEmpty() ? ("\n\n" + res.body) : "");
            mainHandler.post(() -> {{
                lastProbeText = display;
                probeResultTv.setText(display);
                appendHistory("GET " + url + " -> " + res.summary);
            }});
        }});
    }}

    private void appendHistory(String line) {{
        String ts = new SimpleDateFormat("HH:mm:ss", Locale.getDefault()).format(new Date());
        history.add(0, "[" + ts + "] " + line);
        while (history.size() > 10) {{
            history.remove(history.size() - 1);
        }}
        renderHistory();
    }}

    private void renderHistory() {{
        if (history.isEmpty()) {{
            historyTv.setText("暂无记录");
            return;
        }}
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < history.size(); i++) {{
            if (i > 0) sb.append('\n');
            sb.append(history.get(i));
        }}
        historyTv.setText(sb.toString());
    }}

    private void copyText(String label, String text) {{
        if (text == null || text.trim().isEmpty()) {{
            Toast.makeText(this, "暂无可复制内容", Toast.LENGTH_SHORT).show();
            return;
        }}
        ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
        if (cm != null) {{
            cm.setPrimaryClip(ClipData.newPlainText(label, text));
            Toast.makeText(this, "已复制到剪贴板", Toast.LENGTH_SHORT).show();
        }}
    }}
}}
"##,
        pkg = package_name,
        app_name = app_name_java,
        desc = desc_java
    );

    vec![
        ("AndroidManifest.xml".to_string(), manifest),
        ("res/values/strings.xml".to_string(), strings_xml),
        ("res/values/styles.xml".to_string(), styles_xml),
        ("res/drawable/ic_launcher.xml".to_string(), ic_launcher),
        (
            format!("src/{}/QuickToolRunner.java", pkg_path),
            tool_runner,
        ),
        (format!("src/{}/MainActivity.java", pkg_path), main_activity),
    ]
}
