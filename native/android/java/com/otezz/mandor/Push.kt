package com.otezz.mandor

import android.Manifest
import android.app.Activity
import android.app.Application
import android.app.BroadcastOptions
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Binder
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.provider.Settings
import android.util.Base64
import android.util.Log
import dev.rune.RuneActivity
import org.json.JSONObject
import java.lang.ref.WeakReference
import java.util.UUID

/**
 * Notifications while the app is closed: another app such as ntfy, the distributor, receives them
 * and hands them over. This is the app's side of UnifiedPush, by its AND_3 specification. The Rust
 * side (`src/lib.rs`) switches it on and off and tells the computers where to send them.
 */
object Push {
    private const val TAG = "MandorPush"
    private const val DISTRIBUTOR = "org.unifiedpush.android.distributor."
    private const val CONNECTOR = "org.unifiedpush.android.connector."
    const val NEW_ENDPOINT = CONNECTOR + "NEW_ENDPOINT"
    const val MESSAGE = CONNECTOR + "MESSAGE"
    const val UNREGISTERED = CONNECTOR + "UNREGISTERED"
    const val REGISTRATION_FAILED = CONNECTOR + "REGISTRATION_FAILED"
    private const val USUAL = "io.heckel.ntfy"
    private const val B64 = Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING
    private const val ASKED = 0x4d61

    private lateinit var app: Application
    private val main = Handler(Looper.getMainLooper())
    private var activity = WeakReference<Activity>(null)
    private var attached = false

    /** The server's key, while the user is asked whether notifications are allowed. */
    private var asking: String? = null

    /** The sessions open in the app. */
    @Volatile
    private var shown = emptySet<String>()

    @Volatile
    private var inFront = false

    /** Gives this object to the Rust side. */
    private external fun attach()

    /** Something that [look] tells is different. */
    private external fun changed()

    fun start(application: Application) {
        app = application
        app.registerActivityLifecycleCallbacks(object : Application.ActivityLifecycleCallbacks {
            override fun onActivityResumed(a: Activity) = resumed(a)
            override fun onActivityCreated(a: Activity, state: Bundle?) = Unit
            override fun onActivityStarted(a: Activity) = Unit
            override fun onActivityPaused(a: Activity) {
                inFront = false
            }
            override fun onActivityStopped(a: Activity) = Unit
            override fun onActivitySaveInstanceState(a: Activity, state: Bundle) = Unit
            override fun onActivityDestroyed(a: Activity) = Unit
        })
    }

    private fun resumed(a: Activity) {
        activity = WeakReference(a)
        inFront = true
        shown.forEach(::cancel)
        // Approvals belong to no session, and the app shows them wherever it is.
        cancel("")
        if (!attached) {
            // The activity has loaded the library by now.
            attach()
            Scan.attach()
            Shoot.attach()
            attached = true
        }
        asking?.let {
            asking = null
            if (allowed()) register(it) else end("Allow notifications for this app in the phone's settings first.")
        }
        tell()
    }

    private fun tell() {
        if (attached) changed()
    }

    private val kept get() = app.getSharedPreferences("push", Context.MODE_PRIVATE)

    private val manager get() = app.getSystemService(NotificationManager::class.java)

    /** As the user knows it from the phone's settings. */
    private fun name(): String =
        Settings.Global.getString(app.contentResolver, Settings.Global.DEVICE_NAME)
            ?.takeIf { it.isNotBlank() } ?: Build.MODEL

    private fun allowed() = manager.areNotificationsEnabled()

    private fun distributor(): String? {
        val found = app.packageManager.queryBroadcastReceivers(Intent(DISTRIBUTOR + "REGISTER"), 0)
            .map { it.activityInfo.packageName }
        return found.find { it == USUAL } ?: found.firstOrNull()
    }

    // From Rust, on any thread.

    fun look(): String {
        val endpoint = kept.getString("endpoint", null)
        val subscription = endpoint?.let {
            val k = keys()
            val keys = JSONObject()
                .put("p256dh", Base64.encodeToString(k.publicRaw, B64))
                .put("auth", Base64.encodeToString(k.auth, B64))
            JSONObject().put("endpoint", it).put("keys", keys)
        }
        return JSONObject()
            .put("helper", kept.contains("token") || distributor() != null)
            .put("allowed", allowed())
            .put("wanted", kept.contains("token"))
            .putOpt("subscription", subscription)
            .put("device", name())
            .putOpt("trouble", kept.getString("trouble", null))
            .put("troubleAt", kept.getLong("troubleAt", 0))
            .toString()
    }

    fun turnOn(key: String) {
        main.post {
            val on = activity.get()
            if (allowed() || Build.VERSION.SDK_INT < 33 || on == null) {
                register(key)
            } else {
                asking = key
                on.requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), ASKED)
            }
        }
    }

    fun turnOff() {
        val token = kept.getString("token", null)
        val distributor = kept.getString("distributor", null)
        if (token != null && distributor != null) {
            send(distributor, Intent(DISTRIBUTOR + "UNREGISTER").putExtra("token", token))
        }
        end(null)
    }

    /** The sessions on screen, one to a line. Nothing needs to be said about these. */
    fun showing(sessions: String) {
        shown = sessions.lines().filter { it.isNotEmpty() }.toSet()
        if (inFront) shown.forEach(::cancel)
    }

    private fun register(key: String) {
        val distributor = distributor() ?: return end("No app such as ntfy is installed.")
        try {
            keys()
        } catch (e: Exception) {
            Log.w(TAG, "no keys", e)
            return end("This phone can't decrypt notifications.")
        }
        val token = UUID.randomUUID().toString()
        kept.edit()
            .putString("token", token)
            .putString("distributor", distributor)
            .remove("endpoint")
            .remove("trouble")
            .commit()
        val intent = Intent(DISTRIBUTOR + "REGISTER")
            .putExtra("token", token)
            .putExtra("message", "Mandor")
            .putExtra("vapid", key)
        send(distributor, intent)
        tell()
    }

    /** It is off from now on, by itself when there is [trouble]. */
    private fun end(trouble: String?) {
        kept.edit()
            .remove("token")
            .remove("distributor")
            .remove("endpoint")
            .putString("trouble", trouble)
            .putLong("troubleAt", if (trouble == null) 0 else System.currentTimeMillis())
            .commit()
        tell()
    }

    private fun send(distributor: String, intent: Intent) {
        intent.setPackage(distributor)
        intent.putExtra("application", app.packageName)
        // One that was installed and never opened wouldn't get it otherwise.
        intent.addFlags(Intent.FLAG_INCLUDE_STOPPED_PACKAGES)
        // How a distributor knows this app on Android 13 and older.
        val nobody = Intent().setPackage("org.unifiedpush.dummy_app")
        intent.putExtra("pi", PendingIntent.getBroadcast(app, 0, nobody, PendingIntent.FLAG_IMMUTABLE))
        if (Build.VERSION.SDK_INT >= 34) {
            val me = BroadcastOptions.makeBasic().setShareIdentityEnabled(true)
            app.sendBroadcast(intent, null, me.toBundle())
        } else {
            app.sendBroadcast(intent)
        }
    }

    /** Made once and kept: what computers encrypt with. */
    @Synchronized
    private fun keys(): WebPush.Keys {
        val read = { name: String -> kept.getString(name, null)?.let { Base64.decode(it, B64) } }
        val (private, public, auth) = Triple(read("private"), read("public"), read("auth"))
        if (private != null && public != null && auth != null) {
            return WebPush.Keys(WebPush.privateKey(private), public, auth)
        }
        val new = WebPush.generate()
        kept.edit()
            .putString("private", Base64.encodeToString(new.privateKey.encoded, B64))
            .putString("public", Base64.encodeToString(new.publicRaw, B64))
            .putString("auth", Base64.encodeToString(new.auth, B64))
            .commit()
        return new
    }

    /** What the distributor sends, on the main thread. */
    fun receive(intent: Intent) {
        val token = intent.getStringExtra("token") ?: return
        // Any app can send these; only the distributor knows the token.
        if (token != kept.getString("token", null)) return
        val distributor = kept.getString("distributor", null) ?: return
        intent.getStringExtra("id")?.let {
            send(distributor, Intent(DISTRIBUTOR + "MESSAGE_ACK").putExtra("token", token).putExtra("id", it))
        }
        when (intent.action) {
            NEW_ENDPOINT -> {
                kept.edit().putString("endpoint", intent.getStringExtra("endpoint")).commit()
                tell()
            }
            MESSAGE -> try {
                val body = intent.getByteArrayExtra("bytesMessage") ?: return
                show(JSONObject(String(WebPush.decrypt(body, keys()))))
            } catch (e: Exception) {
                Log.w(TAG, "a message is lost", e)
            }
            UNREGISTERED -> end("The app that brings notifications has stopped doing so.")
            REGISTRATION_FAILED -> {
                Log.w(TAG, "refused: ${intent.getStringExtra("reason")}")
                end("The app that brings notifications refused.")
            }
        }
    }

    private fun show(message: JSONObject) {
        val text = { name: String -> if (message.isNull(name)) "" else message.optString(name) }
        val session = text("sessionId")
        if (inFront && session in shown) return
        val channel = when (text("kind")) {
            "done" -> NotificationChannel("done", "Finished turns", NotificationManager.IMPORTANCE_DEFAULT)
            else -> NotificationChannel("attention", "Needs you", NotificationManager.IMPORTANCE_HIGH)
        }
        manager.createNotificationChannel(channel)
        val open = Intent(app, RuneActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        if (session.isNotEmpty()) {
            open.setAction(Intent.ACTION_VIEW).setData(Uri.parse("mandor://session/" + Uri.encode(session)))
        }
        val flags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        val notification = Notification.Builder(app, channel.id)
            // There is no R class, as nothing generates one in build.sh.
            .setSmallIcon(app.resources.getIdentifier("ic_notify", "drawable", app.packageName))
            .setContentTitle(text("title").ifEmpty { "Mandor" })
            .setContentText(text("body"))
            .setStyle(Notification.BigTextStyle().bigText(text("body")))
            .setAutoCancel(true)
            .setContentIntent(PendingIntent.getActivity(app, 0, open, flags))
        // One to a session: a newer one takes its place.
        manager.notify(session, 0, notification.build())
    }

    private fun cancel(session: String) = manager.cancel(session, 0)
}

class MandorApplication : Application() {
    override fun onCreate() {
        super.onCreate()
        Push.start(this)
        Scan.start(this)
        Shoot.start(this)
    }
}

class PushReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) = Push.receive(intent)
}

/** A distributor binds this for a moment, so that the app may work on a message. */
class PushRaiseService : Service() {
    override fun onBind(intent: Intent?): IBinder = Binder()
}
