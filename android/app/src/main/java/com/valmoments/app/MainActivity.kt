package com.valmoments.app

import android.Manifest
import android.app.Activity
import android.app.AlertDialog
import android.content.ClipboardManager
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.LruCache
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.BaseAdapter
import android.widget.Button
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.ProgressBar
import android.widget.TextView
import android.widget.Toast
import com.google.zxing.integration.android.IntentIntegrator
import org.json.JSONObject
import java.io.File
import java.util.concurrent.Executors

private const val BG = 0xFF1C1C1C.toInt()
private const val CARD = 0xFF2A2A2A.toInt()
private const val LINE = 0xFF3A3A3A.toInt()
private const val TXT = 0xFFF2F2F2.toInt()
private const val SUB = 0xFF9A9A9A.toInt()
private const val RED = 0xFFFF4655.toInt()
private const val GREEN = 0xFF4CC38A.toInt()

class Clip(o: JSONObject) {
    val id: String = o.getString("id")
    val kills = o.optInt("kills", 0)
    val type: String = o.optString("type")
    val category: String = o.optString("category")
    val agent: String = o.optString("agent")
    val map: String = o.optString("map")
    val mode: String = o.optString("mode")
    val date: String = o.optString("date")
    val duration = o.optInt("duration", 0)
    val size = o.optLong("size", 0)
    val won: Boolean? = if (o.isNull("won")) null else o.optBoolean("won")
    val kda: String = o.optString("kda")

    val badge: String get() = when (kills) { 5 -> "五杀"; 4 -> "四杀"; 3 -> "三杀"; else -> type.ifBlank { "视频" } }
    val title: String get() = listOf(agent, badge, map).filter { it.isNotBlank() }.joinToString(" · ")
}

class MainActivity : Activity() {
    private val ui = Handler(Looper.getMainLooper())
    private val io = Executors.newFixedThreadPool(3)
    private val thumbs = object : LruCache<String, Bitmap>(24 * 1024 * 1024) {
        override fun sizeOf(key: String, value: Bitmap) = value.byteCount
    }
    private val thumbLoading = HashSet<String>()

    private var clips = listOf<Clip>()
    private var shown = listOf<Clip>()
    private var filter = "all"

    private lateinit var root: LinearLayout
    private lateinit var status: TextView
    private lateinit var list: ListView
    private lateinit var taskBox: LinearLayout
    private lateinit var chips: LinearLayout
    private lateinit var empty: TextView
    private val adapter = ClipAdapter()
    private val onTasks: () -> Unit = { renderTasks(); adapter.notifyDataSetChanged() }
    private var pendingShare: List<Uri> = emptyList()

    private fun dp(v: Int) = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, v.toFloat(), resources.displayMetrics).toInt()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        Transfers.app = applicationContext
        installCrashLog()
        showLastCrash()
        window.statusBarColor = BG
        window.navigationBarColor = BG
        filter = Store.filter(this)
        try {
            val f = File(filesDir, "clips.json")
            if (f.exists()) {
                val arr = JSONObject(f.readText()).getJSONArray("clips")
                clips = (0 until arr.length()).map { Clip(arr.getJSONObject(it)) }
            }
        } catch (_: Exception) {}
        askPermissions()
        handleShare(intent)
        render()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleShare(intent)
        if (intent.action == Intent.ACTION_VIEW) { render(); connect() }
    }

    override fun onResume() {
        super.onResume()
        Transfers.listen(onTasks)
        if (Store.pairing(this) != null) connect()
    }

    override fun onPause() {
        super.onPause()
        Transfers.unlisten(onTasks)
    }

    private fun askPermissions() {
        val need = mutableListOf<String>()
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED)
            need.add(Manifest.permission.POST_NOTIFICATIONS)
        if (Build.VERSION.SDK_INT <= 28 && checkSelfPermission(Manifest.permission.WRITE_EXTERNAL_STORAGE) != PackageManager.PERMISSION_GRANTED)
            need.add(Manifest.permission.WRITE_EXTERNAL_STORAGE)
        if (need.isNotEmpty()) requestPermissions(need.toTypedArray(), 7)
    }

    private fun installCrashLog() {
        val prev = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { t, e ->
            try {
                val sw = java.io.StringWriter()
                e.printStackTrace(java.io.PrintWriter(sw))
                File(filesDir, "crash.txt").writeText("版本 ${packageManager.getPackageInfo(packageName, 0).versionName} · Android ${Build.VERSION.RELEASE} · ${Build.MANUFACTURER} ${Build.MODEL}\n\n$sw")
            } catch (_: Exception) {}
            prev?.uncaughtException(t, e)
        }
    }

    private fun showLastCrash() {
        val f = File(filesDir, "crash.txt")
        if (!f.exists()) return
        val txt = f.readText()
        f.delete()
        AlertDialog.Builder(this).setTitle("上次闪退了").setMessage(txt.take(3000))
            .setPositiveButton("复制错误信息") { _, _ ->
                getSystemService(ClipboardManager::class.java).setPrimaryClip(android.content.ClipData.newPlainText("crash", txt))
                toast("已复制，发给开发者")
            }.setNegativeButton("关闭", null).show()
    }

    private fun handleShare(i: Intent?) {
        if (i == null) return
        if (i.action == Intent.ACTION_VIEW && i.data?.scheme == "valmoments") {
            val p = Pairing.parse(i.data.toString())
            if (p != null) { Store.setPairing(this, p); Transfers.api = null; toast("已配对：" + p.name) }
            else toast("配对码无效")
            return
        }
        val uris = mutableListOf<Uri>()
        if (i.action == Intent.ACTION_SEND) {
            @Suppress("DEPRECATION")
            (i.getParcelableExtra<Uri>(Intent.EXTRA_STREAM))?.let { uris.add(it) }
        } else if (i.action == Intent.ACTION_SEND_MULTIPLE) {
            @Suppress("DEPRECATION")
            i.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM)?.let { uris.addAll(it) }
        }
        if (uris.isNotEmpty()) pendingShare = uris
    }

    // ------------------------------------------------------------------ 界面
    private fun text(s: String, size: Float = 14f, color: Int = TXT, bold: Boolean = false) = TextView(this).apply {
        text = s; textSize = size; setTextColor(color)
        if (bold) typeface = Typeface.DEFAULT_BOLD
    }

    private fun button(s: String, primary: Boolean = false, onClick: () -> Unit) = Button(this).apply {
        text = s; isAllCaps = false; textSize = 13f
        setTextColor(if (primary) Color.WHITE else TXT)
        background = GradientDrawable().apply {
            cornerRadius = dp(8).toFloat()
            setColor(if (primary) RED else 0xFF353535.toInt())
        }
        minHeight = 0; minimumHeight = 0; minWidth = 0; minimumWidth = 0
        setPadding(dp(14), dp(7), dp(14), dp(7))
        stateListAnimator = null
        setOnClickListener { onClick() }
    }

    private fun render() {
        root = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL; setBackgroundColor(BG) }
        setContentView(root)
        // targetSdk 35 起应用默认铺到状态栏下面，这里把状态栏、导航栏的高度让出来
        val base = intArrayOf(0, 0, 0, 0)
        root.setOnApplyWindowInsetsListener { v, ins ->
            val e = IntArray(4)   // 左 上 右 下
            if (Build.VERSION.SDK_INT >= 30) {
                val b = ins.getInsets(android.view.WindowInsets.Type.systemBars() or android.view.WindowInsets.Type.displayCutout())
                e[0] = b.left; e[1] = b.top; e[2] = b.right; e[3] = b.bottom
            } else {
                @Suppress("DEPRECATION")
                e[0] = ins.systemWindowInsetLeft
                @Suppress("DEPRECATION")
                e[1] = ins.systemWindowInsetTop
                @Suppress("DEPRECATION")
                e[2] = ins.systemWindowInsetRight
                @Suppress("DEPRECATION")
                e[3] = ins.systemWindowInsetBottom
            }
            v.setPadding(base[0] + e[0], base[1] + e[1], base[2] + e[2], base[3] + e[3])
            ins
        }
        root.tag = base
        root.requestApplyInsets()
        val p = Store.pairing(this)
        if (p == null) { renderPair(); return }

        val head = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL; gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(16), dp(14), dp(12), dp(8))
        }
        val col = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        col.addView(text("精彩瞬间", 20f, bold = true))
        status = text(p.name + " · 连接中…", 12f, SUB)
        col.addView(status)
        head.addView(col, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
        head.addView(button("传到电脑", true) { pickUpload() })
        val more = button("⋯") { menu() }
        head.addView(more, LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply { leftMargin = dp(8) })
        root.addView(head)

        val hs = HorizontalScrollView(this).apply { isHorizontalScrollBarEnabled = false }
        chips = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL; setPadding(dp(12), 0, dp(12), dp(8)) }
        hs.addView(chips)
        root.addView(hs)
        renderChips()

        taskBox = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(12), 0, dp(12), 0) }
        root.addView(taskBox)

        val frame = FrameLayout(this)
        list = ListView(this).apply {
            divider = null; dividerHeight = 0; adapter = this@MainActivity.adapter
            setPadding(dp(8), 0, dp(8), dp(16)); clipToPadding = false
            selector = android.graphics.drawable.ColorDrawable(Color.TRANSPARENT)
        }
        empty = text("正在读取电脑上的视频…", 14f, SUB).apply { gravity = Gravity.CENTER; setPadding(dp(24), dp(24), dp(24), dp(24)) }
        frame.addView(list)
        frame.addView(empty, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.CENTER))
        root.addView(frame, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))
        renderTasks()
        applyFilter()
    }

    private fun renderPair() {
        root.gravity = Gravity.CENTER
        (root.tag as IntArray).fill(dp(28))
        root.requestApplyInsets()
        root.addView(text("精彩瞬间", 26f, bold = true).apply { gravity = Gravity.CENTER })
        root.addView(text("在电脑上打开「精彩瞬间管理器 → 手机互传」，扫那里的配对二维码。只需要一次。", 14f, SUB).apply {
            gravity = Gravity.CENTER; setPadding(0, dp(12), 0, dp(24))
        })
        root.addView(button("扫码配对", true) {
            try {
                IntentIntegrator(this).setPrompt("扫描电脑「手机互传」页面上的配对二维码")
                    .setBeepEnabled(false).setOrientationLocked(false).initiateScan()
            } catch (e: Throwable) {
                toast("打不开扫码：" + e.javaClass.simpleName + "，可用手机相机扫配对码，或粘贴配对信息")
            }
        })
        root.addView(text("也可以直接用手机自带的相机/扫一扫扫配对码，会自动打开本 App。", 12f, SUB).apply {
            gravity = Gravity.CENTER; setPadding(0, dp(14), 0, 0)
        })
        root.addView(button("粘贴配对信息") { pastePair() }, LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply { topMargin = dp(12) })
    }

    private fun pastePair() {
        val cm = getSystemService(ClipboardManager::class.java)
        val et = EditText(this).apply { setText(cm.primaryClip?.getItemAt(0)?.text ?: ""); setTextColor(TXT) }
        AlertDialog.Builder(this).setTitle("粘贴配对信息").setView(et)
            .setPositiveButton("配对") { _, _ -> savePair(et.text.toString()) }
            .setNegativeButton("取消", null).show()
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode == 42) {
            if (resultCode == RESULT_OK && data != null) {
                val uris = mutableListOf<Uri>()
                data.clipData?.let { cd -> for (i in 0 until cd.itemCount) uris.add(cd.getItemAt(i).uri) }
                if (uris.isEmpty()) data.data?.let { uris.add(it) }
                startUploads(uris)
            }
            return
        }
        val r = IntentIntegrator.parseActivityResult(requestCode, resultCode, data)
        if (r != null) {
            r.contents?.let { savePair(it) }
            return
        }
        @Suppress("DEPRECATION")
        super.onActivityResult(requestCode, resultCode, data)
    }

    private fun savePair(s: String) {
        val p = Pairing.parse(s)
        if (p == null) { toast("不是有效的配对二维码"); return }
        Store.setPairing(this, p)
        Transfers.api = null
        render()
        connect()
    }

    private fun menu() {
        val p = Store.pairing(this) ?: return
        val api = Transfers.api
        val ver = try { packageManager.getPackageInfo(packageName, 0).versionName } catch (_: Exception) { "" }
        val items = arrayOf("刷新", "清除已完成的记录", "重新配对（换电脑或电脑重置了配对）", "App 版本 $ver")
        AlertDialog.Builder(this)
            .setTitle(p.name + if (api != null) "（${api.route}）" else "")
            .setItems(items) { _, w ->
                when (w) {
                    0 -> connect()
                    1 -> Transfers.clearFinished()
                    2 -> { Store.setPairing(this, null); Transfers.api = null; render() }
                }
            }.show()
    }

    private fun renderChips() {
        chips.removeAllViews()
        val cats = listOf("all" to "全部", "5" to "五杀", "4" to "四杀", "3" to "三杀", "multi" to "三杀以上",
            "kill" to "击杀集锦", "death" to "死亡集锦", "other" to "其他", "new" to "未下载")
        for ((k, label) in cats) {
            val n = clips.count { match(it, k) }
            val on = k == filter
            val v = text(if (clips.isEmpty()) label else "$label $n", 13f, if (on) Color.WHITE else TXT).apply {
                setPadding(dp(12), dp(6), dp(12), dp(6))
                background = GradientDrawable().apply {
                    cornerRadius = dp(16).toFloat()
                    setColor(if (on) RED else 0xFF2E2E2E.toInt())
                }
                setOnClickListener { filter = k; Store.setFilter(this@MainActivity, k); renderChips(); applyFilter() }
            }
            chips.addView(v, LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply { rightMargin = dp(8) })
        }
    }

    private fun match(c: Clip, k: String) = when (k) {
        "all" -> true
        "multi" -> c.kills >= 3
        "new" -> !Store.isDone(this, c.id, "orig") && !Store.isDone(this, c.id, "stretch")
        else -> c.category == k
    }

    private fun applyFilter() {
        if (!::list.isInitialized) return
        shown = clips.filter { match(it, filter) }
        adapter.notifyDataSetChanged()
        empty.visibility = if (shown.isEmpty()) View.VISIBLE else View.GONE
        if (clips.isNotEmpty() && shown.isEmpty()) empty.text = "这个分类里没有视频"
    }

    private fun renderTasks() {
        if (!::taskBox.isInitialized) return
        taskBox.removeAllViews()
        val ts = synchronized(Transfers.tasks) { Transfers.tasks.toList() }
            .filter { it.kind == "up" || it.state != "done" || System.currentTimeMillis() < 0 }.take(4)
        for (t in ts) {
            val box = LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL; setPadding(dp(12), dp(8), dp(12), dp(8))
                background = GradientDrawable().apply { cornerRadius = dp(8).toFloat(); setColor(CARD) }
            }
            val row = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL; gravity = Gravity.CENTER_VERTICAL }
            val arrow = if (t.kind == "up") "↑ 传到电脑  " else "↓ "
            row.addView(text(arrow + t.title, 13f).apply { maxLines = 1; ellipsize = android.text.TextUtils.TruncateAt.MIDDLE },
                LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
            val st = when (t.state) {
                "wait" -> "排队中"
                "prepare" -> "电脑转码 ${(t.prep * 100).toInt()}%"
                "run" -> (if (t.total > 0) "${t.percent}%  ${mb(t.done)}/${mb(t.total)}" else mb(t.done)) +
                    (if (t.speed > 0) "  ${mb(t.speed.toLong())}/s" else "")
                "done" -> "完成"
                "cancel" -> "已取消"
                else -> "失败"
            }
            row.addView(text(st, 12f, if (t.state == "done") GREEN else if (t.state == "fail") RED else SUB))
            if (t.state in setOf("wait", "prepare", "run")) row.addView(text("  ✕", 14f, SUB).apply { setOnClickListener { Transfers.cancel(t) } })
            if (t.state in setOf("fail", "cancel")) row.addView(text("  重试", 13f, RED).apply { setOnClickListener { Transfers.retry(t) } })
            box.addView(row)
            if (t.state == "run" || t.state == "prepare") {
                box.addView(ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal).apply {
                    max = 100; progress = if (t.state == "prepare") (t.prep * 100).toInt() else t.percent
                    progressTintList = android.content.res.ColorStateList.valueOf(if (t.kind == "up") GREEN else RED)
                }, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(6)).apply { topMargin = dp(4) })
            }
            if (t.msg.isNotBlank()) box.addView(text(t.msg, 11f, if (t.state == "fail") RED else SUB))
            taskBox.addView(box, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply { bottomMargin = dp(6) })
        }
    }

    private fun mb(b: Long) = if (b >= 1e9) "%.2fGB".format(b / 1e9) else "%.1fMB".format(b / 1e6)

    // ------------------------------------------------------------------ 连接
    private var connecting = false

    private fun connect() {
        val p = Store.pairing(this) ?: return
        if (connecting) return
        connecting = true
        if (::status.isInitialized) {
            status.text = p.name + if (Transfers.api == null) " · 连接中…" else " · 刷新中…"
            status.setTextColor(SUB)
        }
        io.execute {
            try {
                val api = Api(p, Store.direct(this))
                api.pickBase()
                Transfers.api = api
                val info = api.getJson("/api/info")
                // 电脑告诉我们它现在的直连地址（IPv6 会变），记下来；走外网时试试能不能直连
                val dj = info.optJSONArray("direct")
                if (dj != null) {
                    val direct = (0 until dj.length()).map { dj.getString(it).trimEnd('/') }.filter { it.startsWith("http://") }
                    Store.setDirect(this, direct)
                    api.tryDirect(direct)
                }
                val clipsJson = api.getJson("/api/clips")
                try { File(filesDir, "clips.json").writeText(clipsJson.toString()) } catch (_: Exception) {}
                val arr = clipsJson.getJSONArray("clips")
                val cs = (0 until arr.length()).map { Clip(arr.getJSONObject(it)) }
                val queue = api.getJson("/api/queue").getJSONArray("items")
                ui.post {
                    clips = cs
                    if (::status.isInitialized) {
                        status.text = "${info.optString("name", p.name)} · ${api.route} · ${cs.size} 个视频"
                        status.setTextColor(GREEN)
                    }
                    renderChips(); applyFilter()
                    for (i in 0 until queue.length()) {
                        val q = queue.getJSONObject(i)
                        val title = listOf(q.optString("agent"), q.optString("title"), q.optString("map")).filter { it.isNotBlank() }.joinToString(" · ")
                        Transfers.download(q.getString("id"), q.optString("variant", "orig"), title.ifBlank { q.optString("name") }, q.getString("qid"))
                    }
                    if (queue.length() > 0) toast("电脑发来 ${queue.length()} 个视频，正在下载")
                    if (pendingShare.isNotEmpty()) { startUploads(pendingShare); pendingShare = emptyList() }
                }
            } catch (e: Exception) {
                Transfers.api = null
                ui.post {
                    if (::status.isInitialized) { status.text = e.message ?: "连接失败"; status.setTextColor(RED) }
                    if (::empty.isInitialized && clips.isEmpty()) empty.text = (e.message ?: "连接失败") + "\n\n点右上角 ⋯ 刷新"
                    if (e is ApiException && e.code == 401) {
                        AlertDialog.Builder(this).setMessage("电脑那边重置了配对，需要重新扫码。")
                            .setPositiveButton("重新配对") { _, _ -> Store.setPairing(this, null); render() }.show()
                    }
                }
            } finally {
                connecting = false
            }
        }
    }

    private fun pickUpload() {
        val i = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = "*/*"
            putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        }
        @Suppress("DEPRECATION")
        startActivityForResult(i, 42)
    }

    private fun startUploads(uris: List<Uri>) {
        if (Transfers.api == null) { pendingShare = uris; toast("连上电脑后自动开始上传"); connect(); return }
        uris.forEach { Transfers.upload(it) }
        toast("开始传 ${uris.size} 个文件到电脑")
    }

    private fun toast(s: String) = Toast.makeText(this, s, Toast.LENGTH_SHORT).show()

    private fun download(c: Clip, variant: String) {
        if (Transfers.api == null) { toast("还没连上电脑"); return }
        Transfers.download(c.id, variant, c.title + if (variant == "stretch") "（拉伸版）" else "")
    }

    // ------------------------------------------------------------------ 列表
    private fun loadThumb(id: String, iv: ImageView) {
        thumbs.get(id)?.let { iv.setImageBitmap(it); return }
        iv.setImageDrawable(null)
        if (!thumbLoading.add(id)) return
        io.execute {
            val f = File(cacheDir, "thumbs/$id.jpg")
            var bytes: ByteArray? = if (f.exists()) f.readBytes() else null
            if (bytes == null) {
                bytes = Transfers.api?.thumb(id)
                if (bytes != null) { f.parentFile?.mkdirs(); f.writeBytes(bytes) }
            }
            val bm = bytes?.let { BitmapFactory.decodeByteArray(it, 0, it.size, BitmapFactory.Options().apply { inSampleSize = 2 }) }
            ui.post {
                thumbLoading.remove(id)
                if (bm != null) { thumbs.put(id, bm); adapter.notifyDataSetChanged() }
            }
        }
    }

    private class Holder(val thumb: ImageView, val badge: TextView, val title: TextView, val sub: TextView,
                         val bOrig: Button, val bStretch: Button, val state: TextView)

    inner class ClipAdapter : BaseAdapter() {
        override fun getCount() = shown.size
        override fun getItem(i: Int) = shown[i]
        override fun getItemId(i: Int) = i.toLong()

        override fun getView(i: Int, convert: View?, parent: ViewGroup?): View {
            val v: View
            val h: Holder
            if (convert == null) {
                val card = LinearLayout(this@MainActivity).apply {
                    orientation = LinearLayout.HORIZONTAL; setPadding(dp(8), dp(8), dp(8), dp(8))
                    background = GradientDrawable().apply { cornerRadius = dp(10).toFloat(); setColor(CARD) }
                }
                val tf = FrameLayout(this@MainActivity)
                val iv = ImageView(this@MainActivity).apply {
                    scaleType = ImageView.ScaleType.CENTER_CROP
                    background = GradientDrawable().apply { cornerRadius = dp(6).toFloat(); setColor(0xFF1A1A1A.toInt()) }
                    clipToOutline = true
                }
                tf.addView(iv, FrameLayout.LayoutParams(dp(128), dp(72)))
                val badge = text("", 11f, Color.WHITE, true).apply { setPadding(dp(6), dp(1), dp(6), dp(1)) }
                tf.addView(badge, FrameLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT,
                    Gravity.BOTTOM or Gravity.START).apply { setMargins(dp(4), 0, 0, dp(4)) })
                card.addView(tf)
                val col = LinearLayout(this@MainActivity).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(10), 0, 0, 0) }
                val title = text("", 14f, bold = true).apply { maxLines = 1; ellipsize = android.text.TextUtils.TruncateAt.END }
                val sub = text("", 12f, SUB).apply { maxLines = 1 }
                val row = LinearLayout(this@MainActivity).apply { orientation = LinearLayout.HORIZONTAL; gravity = Gravity.CENTER_VERTICAL; setPadding(0, dp(6), 0, 0) }
                val bO = button("原视频") {}
                val bS = button("拉伸版") {}
                row.addView(bO)
                row.addView(bS, LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply { leftMargin = dp(8) })
                val st = text("", 11f, SUB).apply { setPadding(dp(8), 0, 0, 0); maxLines = 1 }
                row.addView(st, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
                col.addView(title); col.addView(sub); col.addView(row)
                card.addView(col, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
                val wrap = FrameLayout(this@MainActivity).apply { setPadding(dp(4), dp(4), dp(4), dp(4)) }
                wrap.addView(card)
                v = wrap
                h = Holder(iv, badge, title, sub, bO, bS, st)
                v.tag = h
            } else {
                v = convert
                h = v.tag as Holder
            }
            val c = shown[i]
            loadThumb(c.id, h.thumb)
            h.badge.text = c.badge
            h.badge.background = GradientDrawable().apply {
                cornerRadius = dp(4).toFloat()
                setColor(when (c.kills) { 5 -> 0xFFD9A400.toInt(); 4 -> 0xFFE06A2C.toInt(); 3 -> 0xFF2E86C1.toInt(); else -> 0xAA000000.toInt() })
            }
            h.title.text = c.title
            val dur = if (c.duration > 0) "%d:%02d".format(c.duration / 60, c.duration % 60) else ""
            val res = when (c.won) { true -> "胜利"; false -> "失败"; else -> "" }
            h.sub.text = listOf(c.date, dur, mb(c.size), res).filter { it.isNotBlank() }.joinToString(" · ")
            h.bOrig.setOnClickListener { download(c, "orig") }
            h.bStretch.setOnClickListener { download(c, "stretch") }
            val to = Transfers.find("d:${c.id}:orig")
            val ts = Transfers.find("d:${c.id}:stretch")
            val act = listOfNotNull(to, ts).firstOrNull { it.state in setOf("wait", "prepare", "run") }
            h.state.setTextColor(SUB)
            h.state.text = when {
                act != null && act.state == "prepare" -> "转码 ${(act.prep * 100).toInt()}%"
                act != null -> "下载 ${act.percent}%"
                Store.isDone(this@MainActivity, c.id, "orig") && Store.isDone(this@MainActivity, c.id, "stretch") -> "✓ 都已下载"
                Store.isDone(this@MainActivity, c.id, "orig") -> "✓ 原视频"
                Store.isDone(this@MainActivity, c.id, "stretch") -> "✓ 拉伸版"
                else -> ""
            }
            if (h.state.text.startsWith("✓")) h.state.setTextColor(GREEN)
            return v
        }
    }
}
