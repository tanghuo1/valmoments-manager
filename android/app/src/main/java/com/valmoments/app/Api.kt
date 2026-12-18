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

    fun filter(c: Context) = sp(c).getString("filter", "all") ?: "all"
    fun setFilter(c: Context, f: String) = sp(c).edit().putString("filter", f).apply()
}

/** 和电脑通信。先试局域网地址（快），不通再走外网域名。 */
class Api(private val p: Pairing) {
    @Volatile var base: String = p.urls.first()
        private set
    @Volatile var viaLan = false
        private set

    /** 所有地址同时探测：局域网 1.5 秒内通了就用局域网，否则用最先通的外网地址。 */
    fun pickBase(): String {
        val q = java.util.concurrent.LinkedBlockingQueue<String>()
        for (u in p.urls) Thread { if (ping(u, if (u.startsWith("https")) 10000 else 1500)) q.offer(u) else q.offer("") }.start()
        val deadline = System.currentTimeMillis() + 11000
        var firstWan: String? = null
        var answered = 0
        val t0 = System.currentTimeMillis()
        while (answered < p.urls.size && System.currentTimeMillis() < deadline) {
            val wait = if (firstWan != null) maxOf(1L, t0 + 1500 - System.currentTimeMillis()) else deadline - System.currentTimeMillis()
            val u = q.poll(wait, java.util.concurrent.TimeUnit.MILLISECONDS)
            if (u == null) { if (firstWan != null) break else continue }
            answered++
            if (u.isEmpty()) continue
            if (u.startsWith("http://")) { base = u; viaLan = true; return u }
            if (firstWan == null) firstWan = u
        }
        firstWan?.let { base = it; viaLan = false; return it }
        throw ApiException(0, "连不上电脑：确认电脑开着、软件开着、手机互传已开启")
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

    /** 分段下载（每段 8MB，用 Range），断了从已下载的位置接着下。progress(已下, 总大小)。返回文件名。 */
    fun download(id: String, variant: String, dest: File, cancel: () -> Boolean, progress: (Long, Long) -> Unit): String {
        val chunk = 8L shl 20
        var got = if (dest.exists()) dest.length() else 0L
        var total = -1L
        var name = "$id.mp4"
        val buf = ByteArray(256 * 1024)
        while (total < 0 || got < total) {
            if (cancel()) throw InterruptedException("已取消")
            val c = open("/api/file/$id?v=$variant", timeout = 20000)
            c.readTimeout = 30000
            c.setRequestProperty("Accept-Encoding", "identity")
            c.setRequestProperty("Range", "bytes=$got-${got + chunk - 1}")
            val code = c.responseCode
            if (code == 416) { c.disconnect(); break }
            check(c)
            if (code == 206) {
                total = c.getHeaderField("Content-Range")?.substringAfter('/')?.toLongOrNull() ?: total
            } else {
                // 服务器不支持分段：整个重下
                total = c.contentLengthLong
                got = 0
                dest.delete()
            }
            c.getHeaderField("Content-Disposition")?.substringAfter("UTF-8''", "")
                ?.takeIf { it.isNotBlank() }?.let { name = java.net.URLDecoder.decode(it, "UTF-8") }
            c.inputStream.use { ins ->
                java.io.FileOutputStream(dest, true).use { out ->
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
            progress(got, total)
            if (code != 206) break
        }
        if (total > 0 && got < total) throw ApiException(0, "下载中断")
        return name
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
