package com.valmoments.app

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.InputStream
import java.io.OutputStream
import java.net.HttpURLConnection
import java.net.URL

class ApiException(val code: Int, msg: String) : Exception(msg)

/** 配对信息：电脑名、地址列表（外网 https + 局域网 http）、token。 */
data class Pairing(val name: String, val urls: List<String>, val token: String) {
    fun toJson(): String = JSONObject().put("n", name).put("u", JSONArray(urls)).put("t", token).toString()

    companion object {
        fun parse(text: String): Pairing? = try {
            var raw = text.trim()
            if (raw.startsWith("valmoments://")) {
                val d = android.net.Uri.parse(raw).getQueryParameter("d") ?: ""
                raw = String(android.util.Base64.decode(d, android.util.Base64.URL_SAFE or android.util.Base64.NO_WRAP or android.util.Base64.NO_PADDING), Charsets.UTF_8)
            }
            val o = JSONObject(raw)
            val u = o.getJSONArray("u")
            val urls = (0 until u.length()).map { u.getString(it).trimEnd('/') }.filter { it.startsWith("http") }
            val t = o.getString("t")
            if (urls.isEmpty() || t.isBlank()) null else Pairing(o.optString("n", "电脑"), urls, t)
        } catch (e: Exception) {
            null
        }
    }
}

object Store {
    private fun sp(c: Context) = c.getSharedPreferences("vm", Context.MODE_PRIVATE)

    fun pairing(c: Context): Pairing? = sp(c).getString("pair", null)?.let { Pairing.parse(it) }
    fun setPairing(c: Context, p: Pairing?) {
        sp(c).edit().apply { if (p == null) remove("pair") else putString("pair", p.toJson()) }.apply()
    }

    fun isDone(c: Context, id: String, v: String) = sp(c).getBoolean("dl:$id:$v", false)
    fun setDone(c: Context, id: String, v: String) = sp(c).edit().putBoolean("dl:$id:$v", true).apply()

    /** 电脑上次告诉我们的直连地址（局域网 / IPv6），下次连接时一起探测。 */
    fun direct(c: Context): List<String> =
        (sp(c).getString("direct", "") ?: "").split('\n').filter { it.startsWith("http") }
    fun setDirect(c: Context, urls: List<String>) = sp(c).edit().putString("direct", urls.joinToString("\n")).apply()

    fun filter(c: Context) = sp(c).getString("filter", "all") ?: "all"
    fun setFilter(c: Context, f: String) = sp(c).edit().putString("filter", f).apply()
}

/** 和电脑通信。所有地址同时探测：局域网 / IPv6 直连优先（快），都不通再走外网域名。 */
class Api(private val p: Pairing, extra: List<String> = emptyList()) {
    private val urls = (p.urls + extra).distinct()
    @Volatile var base: String = p.urls.first()
        private set
    @Volatile var viaLan = false
        private set

    /** 现在走的线路：局域网 / IPv6直连 / 外网 */
    val route: String get() = routeOf(base)

    companion object {
        fun routeOf(u: String) = when {
            u.startsWith("https://") -> "外网"
            u.startsWith("http://[") -> "IPv6直连"
            else -> "局域网"
        }
    }

    fun pickBase(): String {
        val q = java.util.concurrent.LinkedBlockingQueue<String>()
        for (u in urls) Thread { q.offer(if (ping(u, if (u.startsWith("https")) 10000 else 2500)) u else "") }.start()
        val deadline = System.currentTimeMillis() + 11000
        var firstWan: String? = null
        var wanAt = 0L
        var answered = 0
        while (answered < urls.size && System.currentTimeMillis() < deadline) {
            // 外网先通了也再等 1.5 秒，给局域网 / 直连一个机会
            val wait = if (firstWan != null) maxOf(1L, wanAt + 1500 - System.currentTimeMillis()) else deadline - System.currentTimeMillis()
            val u = q.poll(wait, java.util.concurrent.TimeUnit.MILLISECONDS)
            if (u == null) { if (firstWan != null) break else continue }
            answered++
            if (u.isEmpty()) continue
            if (u.startsWith("http://")) { base = u; viaLan = true; return u }
            if (firstWan == null) { firstWan = u; wanAt = System.currentTimeMillis() }
        }
        firstWan?.let { base = it; viaLan = false; return it }
        throw ApiException(0, "连不上电脑：确认电脑开着、软件开着、手机互传已开启")
    }

    /** 连上以后，用电脑给的直连地址再试一次；通了就切过去。返回是否切换。 */
    fun tryDirect(cands: List<String>): Boolean {
        if (!base.startsWith("https://")) return false
        val q = java.util.concurrent.LinkedBlockingQueue<String>()
        val list = cands.filter { it.startsWith("http://") }.distinct()
        if (list.isEmpty()) return false
        for (u in list) Thread { q.offer(if (ping(u, 3000)) u else "") }.start()
        repeat(list.size) {
            val u = q.poll(3500, java.util.concurrent.TimeUnit.MILLISECONDS) ?: return false
            if (u.isNotEmpty()) { base = u; viaLan = true; return true }
        }
        return false
    }

    private fun ping(u: String, timeout: Int): Boolean = try {
        val c = URL("$u/api/ping").openConnection() as HttpURLConnection
        c.connectTimeout = timeout
        c.readTimeout = timeout
        val ok = c.responseCode == 200 && c.inputStream.bufferedReader().readText().contains("ValMoments")
        c.disconnect()
        ok
    } catch (e: Exception) {
        false
    }

    fun open(path: String, method: String = "GET", timeout: Int = 20000): HttpURLConnection {
        val c = URL(base + path).openConnection() as HttpURLConnection
        c.requestMethod = method
        c.connectTimeout = timeout
        c.readTimeout = 60000
        c.setRequestProperty("X-VM-Token", p.token)
        return c
    }

    private fun check(c: HttpURLConnection): HttpURLConnection {
        val code = c.responseCode
        if (code >= 400) {
            val msg = try {
                JSONObject(c.errorStream?.bufferedReader()?.readText() ?: "{}").optString("error", "")
            } catch (e: Exception) {
                ""
            }
            c.disconnect()
            throw ApiException(code, if (code == 401) "配对已失效，请重新扫码配对" else (msg.ifBlank { "电脑返回错误 $code" }))
        }
        return c
    }

    fun getJson(path: String): JSONObject {
        val c = check(open(path))
        return c.inputStream.bufferedReader().use { JSONObject(it.readText()) }.also { c.disconnect() }
    }

    fun postJson(path: String, body: JSONObject? = null): JSONObject {
        val c = open(path, "POST")
        val b = (body?.toString() ?: "").toByteArray()
        c.doOutput = true
        c.setRequestProperty("Content-Type", "application/json")
        c.setFixedLengthStreamingMode(b.size)
        c.outputStream.use { it.write(b) }
        check(c)
        return c.inputStream.bufferedReader().use { JSONObject(it.readText().ifBlank { "{}" }) }.also { c.disconnect() }
    }

    fun thumb(id: String): ByteArray? = try {
        val c = open("/api/thumb/$id", timeout = 10000)
        if (c.responseCode == 200) c.inputStream.use { it.readBytes() } else null
    } catch (e: Exception) {
        null
    }

    /**
     * 多线程分段下载：文件按 4MB 切块，4 条连接同时下（外网单条连接慢，并发能成倍提速）。
     * 已完成的块记在 dest.parts 里，断了 / 重启 App 后只补没下完的块。progress(已下, 总大小)。返回文件名。
     */
    fun download(id: String, variant: String, dest: File, cancel: () -> Boolean, progress: (Long, Long) -> Unit): String {
        val path = "/api/file/$id?v=$variant"
        // 先拿总大小和文件名
        val c0 = open(path, timeout = 20000)
        c0.setRequestProperty("Accept-Encoding", "identity")
        c0.setRequestProperty("Range", "bytes=0-0")
        val code0 = c0.responseCode
        check(c0)
        val name = c0.getHeaderField("Content-Disposition")?.substringAfter("UTF-8''", "")
            ?.takeIf { it.isNotBlank() }?.let { java.net.URLDecoder.decode(it, "UTF-8") } ?: "$id.mp4"
        val total = if (code0 == 206) c0.getHeaderField("Content-Range")?.substringAfter('/')?.toLongOrNull() ?: -1L else -1L
        try { c0.inputStream.use { it.readBytes() } } catch (_: Exception) {}
        c0.disconnect()
        if (total <= 0) return downloadWhole(path, dest, cancel, progress).let { name }

        val chunk = 4L shl 20
        val n = ((total + chunk - 1) / chunk).toInt()
        val partsFile = File(dest.path + ".parts")
        val done = BooleanArray(n)
        val saved = try { partsFile.readText() } catch (_: Exception) { "" }
        if (dest.exists() && dest.length() == total && saved.length == n) {
            for (i in 0 until n) done[i] = saved[i] == '1'
        } else {
            dest.delete()
            java.io.RandomAccessFile(dest, "rw").use { it.setLength(total) }
        }
        fun size(i: Int) = minOf(chunk, total - i * chunk)
        val got = java.util.concurrent.atomic.AtomicLong((0 until n).filter { done[it] }.sumOf { size(it) })
        val todo = (0 until n).filter { !done[it] }
        val next = java.util.concurrent.atomic.AtomicInteger(0)
        val failed = java.util.concurrent.atomic.AtomicReference<Exception?>(null)
        val lock = Object()
        var lastSave = 0L
        var lastProg = 0L
        fun saveParts(force: Boolean) {
            synchronized(lock) {
                val now = System.currentTimeMillis()
                if (!force && now - lastSave < 1000) return
                lastSave = now
                partsFile.writeText(String(CharArray(n) { if (done[it]) '1' else '0' }))
            }
        }
        fun report() {
            val now = System.currentTimeMillis()
            synchronized(lock) { if (now - lastProg < 300) return; lastProg = now }
            progress(got.get(), total)
        }
        val workers = (1..minOf(4, maxOf(1, todo.size))).map {
            Thread {
                val buf = ByteArray(128 * 1024)
                java.io.RandomAccessFile(dest, "rw").use { raf ->
                    while (failed.get() == null && !cancel()) {
                        val k = next.getAndIncrement()
                        if (k >= todo.size) break
                        val i = todo[k]
                        val from = i * chunk
                        val to = from + size(i) - 1
                        var tries = 0
                        while (true) {
                            var wrote = 0L
                            try {
                                val c = open(path, timeout = 15000)
                                c.readTimeout = 20000
                                c.setRequestProperty("Accept-Encoding", "identity")
                                c.setRequestProperty("Range", "bytes=$from-$to")
                                if (c.responseCode != 206) { check(c); throw ApiException(0, "电脑没按分段返回") }
                                c.inputStream.use { ins ->
                                    var pos = from
                                    while (true) {
                                        if (cancel()) throw InterruptedException("已取消")
                                        val r = ins.read(buf)
                                        if (r < 0) break
                                        synchronized(raf) { raf.seek(pos); raf.write(buf, 0, r) }
                                        pos += r; wrote += r
                                        got.addAndGet(r.toLong())
                                        report()
                                    }
                                }
                                c.disconnect()
                                if (wrote != size(i)) throw ApiException(0, "这一段没下完整")
                                synchronized(lock) { done[i] = true }
                                saveParts(false)
                                break
                            } catch (e: InterruptedException) {
                                got.addAndGet(-wrote)
                                failed.compareAndSet(null, e); break
                            } catch (e: Exception) {
                                got.addAndGet(-wrote)
                                if (e is ApiException && e.code in listOf(401, 404, 409)) { failed.compareAndSet(null, e); break }
                                if (++tries >= 5) { failed.compareAndSet(null, e); break }
                                try { Thread.sleep(800L * tries) } catch (_: InterruptedException) {}
                            }
                        }
                    }
                }
            }.apply { start() }
        }
        workers.forEach { it.join() }
        saveParts(true)
        progress(got.get(), total)
        failed.get()?.let { throw it }
        if (cancel()) throw InterruptedException("已取消")
        if (done.any { !it }) throw ApiException(0, "下载中断")
        partsFile.delete()
        return name
    }

    /** 电脑不支持分段时的退路：整个文件一条连接下。 */
    private fun downloadWhole(path: String, dest: File, cancel: () -> Boolean, progress: (Long, Long) -> Unit) {
        val c = check(open(path, timeout = 20000))
        val total = c.contentLengthLong
        var got = 0L
        dest.delete()
        c.inputStream.use { ins ->
            java.io.FileOutputStream(dest).use { out ->
                val buf = ByteArray(256 * 1024)
                var last = 0L
                while (true) {
                    if (cancel()) throw InterruptedException("已取消")
                    val n = ins.read(buf)
                    if (n < 0) break
                    out.write(buf, 0, n)
                    got += n
                    val now = System.currentTimeMillis()
                    if (now - last > 300) { last = now; progress(got, total) }
                }
            }
        }
        c.disconnect()
        if (total > 0 && got < total) throw ApiException(0, "下载中断")
    }

    /** 分片上传：每片不超过 maxChunk（Cloudflare 免费版单次 100MB 上限）。 */
    fun upload(name: String, size: Long, openStream: () -> InputStream, cancel: () -> Boolean,
               progress: (Long, Long) -> Unit): String {
        val init = postJson("/api/upload/init", JSONObject().put("name", name).put("size", size))
        val uid = init.getString("uid")
        var off = init.optLong("offset", 0)
        val maxChunk = minOf(init.optLong("maxChunk", 90L shl 20), 48L shl 20)
        openStream().use { ins ->
            var skipped = 0L
            while (skipped < off) {
                val s = ins.skip(off - skipped)
                if (s <= 0) break
                skipped += s
            }
            val buf = ByteArray(256 * 1024)
            while (off < size) {
                if (cancel()) throw InterruptedException("已取消")
                val len = minOf(maxChunk, size - off)
                val c = open("/api/upload/$uid?offset=$off", "PUT")
                c.doOutput = true
                c.setRequestProperty("Content-Type", "application/octet-stream")
                c.setFixedLengthStreamingMode(len)
                c.outputStream.use { out: OutputStream ->
                    var left = len
                    var last = 0L
                    while (left > 0) {
                        val n = ins.read(buf, 0, minOf(buf.size.toLong(), left).toInt())
                        if (n < 0) throw ApiException(0, "读取文件失败")
                        out.write(buf, 0, n)
                        left -= n
                        val now = System.currentTimeMillis()
                        if (now - last > 300) { last = now; progress(off + (len - left), size) }
                    }
                }
                val r = check(c).inputStream.bufferedReader().use { JSONObject(it.readText()) }
                c.disconnect()
                off = r.getLong("offset")
                progress(off, size)
            }
        }
        return postJson("/api/upload/$uid/finish").optString("path")
    }
}
