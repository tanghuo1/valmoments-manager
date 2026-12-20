package com.valmoments.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.provider.MediaStore
import android.provider.OpenableColumns
import java.io.File
import java.util.concurrent.Executors

/** 一条传输任务。界面只读这些字段。 */
class Task(
    val key: String,
    val kind: String,          // down / up
    val title: String,
    val clipId: String = "",
    val variant: String = "orig",
    val qid: String = "",
    val uri: Uri? = null,
) {
    @Volatile var state = "wait"    // wait / prepare / run / done / fail / cancel
    @Volatile var done = 0L
    @Volatile var total = 0L
    @Volatile var prep = 0.0
    @Volatile var msg = ""
    @Volatile var cancelled = false
    @Volatile var speed = 0.0          // 字节/秒
    private var spT = 0L
    private var spB = 0L

    @Synchronized fun tick(got: Long, tot: Long) {
        val now = System.currentTimeMillis()
        if (spT == 0L) { spT = now; spB = got }
        else if (now - spT >= 1500) {
            val s = (got - spB) * 1000.0 / (now - spT)
            speed = if (speed == 0.0) s else speed * 0.5 + s * 0.5
            spT = now; spB = got
        }
        done = got; total = tot
    }

    val percent: Int get() = if (total > 0) ((done * 100) / total).toInt() else 0
}

/** 全局传输队列：下载 2 个并行、上传 1 个。状态变化回调到主线程。 */
object Transfers {
    val tasks = mutableListOf<Task>()
    private val listeners = mutableListOf<() -> Unit>()
    private val main = Handler(Looper.getMainLooper())
    private val downPool = Executors.newFixedThreadPool(2)
    private val upPool = Executors.newSingleThreadExecutor()
    @Volatile var api: Api? = null
    lateinit var app: Context

    fun listen(l: () -> Unit) { listeners.add(l) }
    fun unlisten(l: () -> Unit) { listeners.remove(l) }

    private var pending = false
    fun changed() {
        if (pending) return
        pending = true
        main.postDelayed({ pending = false; listeners.toList().forEach { it() }; TransferService.refresh(app) }, 120)
    }

    fun active() = synchronized(tasks) { tasks.count { it.state in setOf("wait", "prepare", "run") } }

    fun find(key: String) = synchronized(tasks) { tasks.firstOrNull { it.key == key } }

    fun download(clipId: String, variant: String, title: String, qid: String = ""): Task {
        val key = "d:$clipId:$variant"
        find(key)?.let { if (it.state in setOf("wait", "prepare", "run")) return it }
        val t = Task(key, "down", title, clipId, variant, qid)
        synchronized(tasks) { tasks.removeAll { it.key == key }; tasks.add(0, t) }
        TransferService.start(app)
        downPool.execute { runDown(t) }
        changed()
        return t
    }

    fun upload(uri: Uri): Task {
        var name = "file"
        var size = -1L
        app.contentResolver.query(uri, null, null, null, null)?.use { c ->
            if (c.moveToFirst()) {
                val ni = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                val si = c.getColumnIndex(OpenableColumns.SIZE)
                if (ni >= 0) name = c.getString(ni) ?: name
                if (si >= 0 && !c.isNull(si)) size = c.getLong(si)
            }
        }
        val t = Task("u:$uri", "up", name, uri = uri)
        t.total = size
        synchronized(tasks) { tasks.removeAll { it.key == t.key }; tasks.add(0, t) }
        TransferService.start(app)
        upPool.execute { runUp(t) }
        changed()
        return t
    }

    fun retry(t: Task) {
        if (t.kind == "down") download(t.clipId, t.variant, t.title, t.qid) else t.uri?.let { upload(it) }
    }

    fun cancel(t: Task) { t.cancelled = true; if (t.state == "wait") { t.state = "cancel"; changed() } }

    fun clearFinished() {
        synchronized(tasks) { tasks.removeAll { it.state in setOf("done", "fail", "cancel") } }
        changed()
    }

    private fun <T> withRetry(t: Task, block: () -> T): T {
        var wait = 2000L
        var last: Exception? = null
        repeat(4) {
            if (t.cancelled) throw InterruptedException("已取消")
            try {
                return block()
            } catch (e: InterruptedException) {
                throw e
            } catch (e: ApiException) {
                if (e.code in 400..499 && e.code != 409) throw e
                last = e
            } catch (e: Exception) {
                last = e
            }
            t.msg = "网络断了，${wait / 1000} 秒后重试…"
            changed()
            Thread.sleep(wait)
            wait *= 2
            try { api?.pickBase() } catch (_: Exception) {}
        }
        throw last ?: Exception("失败")
    }

    private fun runDown(t: Task) {
        val a = api ?: run { t.state = "fail"; t.msg = "未连接"; changed(); return }
        val wl = (app.getSystemService(Context.POWER_SERVICE) as PowerManager)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "vm:down")
        wl.acquire(60 * 60 * 1000L)
        try {
            if (t.variant == "stretch") {
                t.state = "prepare"; changed()
                while (true) {
                    if (t.cancelled) throw InterruptedException("已取消")
                    val st = withRetry(t) { a.getJson("/api/prepare/${t.clipId}?v=stretch") }
                    when (st.optString("state")) {
                        "ready" -> break
                        "error" -> throw ApiException(0, "电脑转码失败：" + st.optString("error"))
                        else -> { t.prep = st.optDouble("progress", 0.0); t.msg = ""; changed(); Thread.sleep(1500) }
                    }
                }
            }
            t.state = "run"; t.msg = ""; changed()
            val dir = File(app.cacheDir, "dl").apply { mkdirs() }
            val tmp = File(dir, "${t.clipId}_${t.variant}.part")
            val name = withRetry(t) {
                a.download(t.clipId, t.variant, tmp, { t.cancelled }) { got, total ->
                    t.tick(got, total); t.msg = ""; changed()
                }
            }
            saveToGallery(tmp, name)
            tmp.delete()
            Store.setDone(app, t.clipId, t.variant)
            if (t.qid.isNotEmpty()) try { a.postJson("/api/queue/${t.qid}/done") } catch (_: Exception) {}
            t.state = "done"; t.msg = "已存到相册 Movies/ValMoments"
        } catch (e: InterruptedException) {
            t.state = "cancel"; t.msg = "已取消"
        } catch (e: Exception) {
            t.state = "fail"; t.msg = e.message ?: "下载失败"
        } finally {
            if (wl.isHeld) wl.release()
            changed()
        }
    }

    private fun runUp(t: Task) {
        val a = api ?: run { t.state = "fail"; t.msg = "未连接"; changed(); return }
        val uri = t.uri ?: return
        try {
            if (t.cancelled) throw InterruptedException()
            if (t.total < 0) throw ApiException(0, "读不出文件大小")
            t.state = "run"; changed()
            val path = withRetry(t) {
                a.upload(t.title, t.total, { app.contentResolver.openInputStream(uri) ?: throw ApiException(0, "打不开文件") },
                    { t.cancelled }) { got, total -> t.tick(got, total); t.msg = ""; changed() }
            }
            t.state = "done"; t.msg = "已存到电脑：" + path.substringAfterLast('\\').substringAfterLast('/')
        } catch (e: InterruptedException) {
            t.state = "cancel"; t.msg = "已取消"
        } catch (e: Exception) {
            t.state = "fail"; t.msg = e.message ?: "上传失败"
        } finally {
            changed()
        }
    }

    private fun saveToGallery(src: File, name: String) {
        val r = app.contentResolver
        if (Build.VERSION.SDK_INT >= 29) {
            val v = ContentValues().apply {
                put(MediaStore.Video.Media.DISPLAY_NAME, name)
                put(MediaStore.Video.Media.MIME_TYPE, "video/mp4")
                put(MediaStore.Video.Media.RELATIVE_PATH, Environment.DIRECTORY_MOVIES + "/ValMoments")
                put(MediaStore.Video.Media.IS_PENDING, 1)
            }
            val uri = r.insert(MediaStore.Video.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY), v)
                ?: throw ApiException(0, "存相册失败")
            r.openOutputStream(uri)!!.use { out -> src.inputStream().use { it.copyTo(out, 1 shl 20) } }
            v.clear()
            v.put(MediaStore.Video.Media.IS_PENDING, 0)
            r.update(uri, v, null, null)
        } else {
            @Suppress("DEPRECATION")
            val dir = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_MOVIES), "ValMoments")
            dir.mkdirs()
            var f = File(dir, name)
            var i = 2
            while (f.exists()) { f = File(dir, name.substringBeforeLast('.') + " ($i)." + name.substringAfterLast('.')); i++ }
            src.copyTo(f)
            android.media.MediaScannerConnection.scanFile(app, arrayOf(f.absolutePath), arrayOf("video/mp4"), null)
        }
    }
}

/** 前台服务：有传输时保持运行（切到后台、锁屏也不断），并在通知栏显示进度。 */
class TransferService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val n = build(this)
        if (Build.VERSION.SDK_INT >= 29) startForeground(1, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
        else startForeground(1, n)
        if (Transfers.active() == 0) stopSelf()
        return START_NOT_STICKY
    }

    companion object {
        private const val CH = "transfer"
        @Volatile private var running = false

        fun start(c: Context) {
            if (running) return
            running = true
            try {
                if (Build.VERSION.SDK_INT >= 26) c.startForegroundService(Intent(c, TransferService::class.java))
                else c.startService(Intent(c, TransferService::class.java))
            } catch (e: Exception) {
                running = false
            }
        }

        fun refresh(c: Context) {
            val nm = c.getSystemService(NotificationManager::class.java)
            if (Transfers.active() == 0) {
                if (running) {
                    running = false
                    c.stopService(Intent(c, TransferService::class.java))
                }
                return
            }
            if (running) nm.notify(1, build(c))
        }

        fun build(c: Context): Notification {
            val nm = c.getSystemService(NotificationManager::class.java)
            if (nm.getNotificationChannel(CH) == null) {
                nm.createNotificationChannel(NotificationChannel(CH, "传输进度", NotificationManager.IMPORTANCE_LOW))
            }
            val act = Transfers.tasks.toList().filter { it.state in setOf("wait", "prepare", "run") }
            val cur = act.firstOrNull { it.state == "run" } ?: act.firstOrNull()
            val pi = android.app.PendingIntent.getActivity(c, 0, Intent(c, MainActivity::class.java),
                android.app.PendingIntent.FLAG_IMMUTABLE or android.app.PendingIntent.FLAG_UPDATE_CURRENT)
            val b = Notification.Builder(c, CH)
                .setSmallIcon(android.R.drawable.stat_sys_download)
                .setContentTitle(if (act.size > 1) "正在传输 ${act.size} 个" else "正在传输")
                .setContentText(cur?.title ?: "")
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .setContentIntent(pi)
            if (cur != null && cur.state == "run" && cur.total > 0) b.setProgress(100, cur.percent, false)
            else b.setProgress(0, 0, true)
            return b.build()
        }
    }
}
