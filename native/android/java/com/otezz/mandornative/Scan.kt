package com.otezz.mandornative

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.ImageFormat
import android.graphics.drawable.GradientDrawable
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.media.ImageReader
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import android.util.Size
import android.view.Gravity
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowInsets
import android.widget.FrameLayout
import android.widget.TextView
import kotlin.math.max

/** Reading a QR code. The Rust side (`src/scan.rs`) opens the screen and knows the codes. */
object Scan {
    private lateinit var app: Context

    fun start(context: Context) {
        app = context
    }

    /** Gives this object to the Rust side. */
    external fun attach()

    /** The link in a picture's brightness; empty when it holds another code, null without any. */
    external fun read(luma: ByteArray, width: Int, height: Int, stride: Int): String?

    external fun found(link: String)

    external fun failed(why: String)

    // From Rust, on any thread.
    fun open() {
        app.startActivity(Intent(app, ScanActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }
}

/** What the camera sees, until a code of Mandor's is in it. */
class ScanActivity : Activity(), SurfaceHolder.Callback {
    private lateinit var frame: FrameLayout
    private lateinit var view: SurfaceView
    private lateinit var words: TextView
    private var thread: HandlerThread? = null
    private var camera: CameraDevice? = null
    private var reader: ImageReader? = null
    private var ready = false
    private var done = false

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        val dp = resources.displayMetrics.density
        fun label(text: String) = TextView(this).apply {
            this.text = text
            textSize = 16f
            setTextColor(Color.WHITE)
            gravity = Gravity.CENTER
            background = GradientDrawable().apply {
                setColor(Color.argb(190, 0, 0, 0))
                cornerRadius = 10 * dp
            }
            val pad = (14 * dp).toInt()
            setPadding(pad, pad, pad, pad)
        }
        view = SurfaceView(this)
        words = label(HINT)
        val back = label("Cancel").apply {
            isClickable = true
            isFocusable = true
            setOnClickListener { finish() }
        }
        frame = FrameLayout(this).apply {
            setBackgroundColor(Color.BLACK)
            addView(view, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT, Gravity.CENTER))
        }
        val over = FrameLayout(this).apply {
            val edge = (24 * dp).toInt()
            setPadding(edge, edge, edge, edge)
            addView(words, FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT, Gravity.TOP or Gravity.CENTER_HORIZONTAL))
            addView(back, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT, Gravity.BOTTOM))
            setOnApplyWindowInsetsListener { v, insets ->
                val (top, bottom) = if (android.os.Build.VERSION.SDK_INT >= 30) {
                    val bars = WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout()
                    insets.getInsets(bars).run { top to bottom }
                } else {
                    insets.systemWindowInsetTop to insets.systemWindowInsetBottom
                }
                v.setPadding(edge, edge + top, edge, edge + bottom)
                insets
            }
        }
        frame.addView(over, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
        setContentView(frame)
        view.holder.addCallback(this)
        if (!allowed() && state == null) requestPermissions(arrayOf(Manifest.permission.CAMERA), 1)
    }

    private fun allowed() =
        checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED

    override fun onRequestPermissionsResult(code: Int, names: Array<String>, results: IntArray) {
        // Empty when the question was cut short; it comes back with the screen then.
        if (results.isEmpty()) return finish()
        if (allowed()) open() else fail("Allow the camera for this app in the phone's settings to scan.")
    }

    private fun fail(why: String) {
        if (done) return
        done = true
        Scan.failed(why)
        finish()
    }

    override fun onResume() {
        super.onResume()
        open()
    }

    override fun onPause() {
        close()
        super.onPause()
    }

    override fun surfaceCreated(holder: SurfaceHolder) = Unit

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        ready = true
        open()
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        ready = false
        close()
    }

    @SuppressLint("MissingPermission")
    private fun open() {
        if (!ready || done || thread != null || !allowed()) return
        val manager = getSystemService(CameraManager::class.java)
        try {
            val id = manager.cameraIdList.let { ids ->
                fun facing(id: String) = manager.getCameraCharacteristics(id).get(CameraCharacteristics.LENS_FACING)
                ids.find { facing(it) == CameraCharacteristics.LENS_FACING_BACK } ?: ids.firstOrNull()
            } ?: return fail("This phone has no camera.")
            val about = manager.getCameraCharacteristics(id)
            val sizes = about.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)!!
                .getOutputSizes(ImageFormat.YUV_420_888)
            val size = sizes.filter { max(it.width, it.height) <= 1280 }.maxByOrNull { it.width * it.height }
                ?: sizes.minByOrNull { it.width * it.height }!!
            fill(size, about.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 90)
            val thread = HandlerThread("scan").also { it.start() }
            this.thread = thread
            val handler = Handler(thread.looper)
            val reader = ImageReader.newInstance(size.width, size.height, ImageFormat.YUV_420_888, 2)
            this.reader = reader
            reader.setOnImageAvailableListener(::look, handler)
            manager.openCamera(id, object : CameraDevice.StateCallback() {
                override fun onOpened(camera: CameraDevice) {
                    runOnUiThread {
                        if (this@ScanActivity.thread !== thread) return@runOnUiThread camera.close()
                        this@ScanActivity.camera = camera
                        show(camera, reader, about, handler)
                    }
                }
                override fun onDisconnected(camera: CameraDevice) = camera.close()
                override fun onError(camera: CameraDevice, error: Int) {
                    camera.close()
                    runOnUiThread { fail("The camera doesn't start. Is another app using it?") }
                }
            }, handler)
        } catch (e: Exception) {
            Log.w(TAG, "no camera", e)
            fail("The camera doesn't start. Is another app using it?")
        }
    }

    /** The picture fills the screen, and is cut off where it has another shape. */
    private fun fill(size: Size, sensor: Int) {
        view.holder.setFixedSize(size.width, size.height)
        @Suppress("DEPRECATION")
        val turned = (sensor - windowManager.defaultDisplay.rotation * 90) % 180 != 0
        val (w, h) = if (turned) size.height to size.width else size.width to size.height
        val scale = max(frame.width / w.toFloat(), frame.height / h.toFloat())
        val (width, height) = (w * scale).toInt() to (h * scale).toInt()
        val now = view.layoutParams
        if (now.width != width || now.height != height) {
            view.layoutParams = FrameLayout.LayoutParams(width, height, Gravity.CENTER)
        }
    }

    @Suppress("DEPRECATION")
    private fun show(camera: CameraDevice, reader: ImageReader, about: CameraCharacteristics, handler: Handler) {
        val outputs = listOf(view.holder.surface, reader.surface)
        try {
            camera.createCaptureSession(outputs, object : CameraCaptureSession.StateCallback() {
                override fun onConfigured(session: CameraCaptureSession) {
                    try {
                        val request = camera.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW)
                        outputs.forEach(request::addTarget)
                        val sharp = CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE
                        if (about.get(CameraCharacteristics.CONTROL_AF_AVAILABLE_MODES)?.contains(sharp) == true) {
                            request.set(CaptureRequest.CONTROL_AF_MODE, sharp)
                        }
                        session.setRepeatingRequest(request.build(), null, handler)
                    } catch (e: Exception) {
                        // Closed in the meantime.
                        Log.w(TAG, "no pictures", e)
                    }
                }
                override fun onConfigureFailed(session: CameraCaptureSession) {
                    runOnUiThread { fail("The camera can't be used for scanning.") }
                }
            }, handler)
        } catch (e: Exception) {
            Log.w(TAG, "no pictures", e)
        }
    }

    private var luma = ByteArray(0)

    /** On the camera's thread. */
    private fun look(reader: ImageReader) {
        val link = try {
            reader.acquireLatestImage()?.use { image ->
                val plane = image.planes[0]
                val bytes = plane.buffer
                if (luma.size != bytes.remaining()) luma = ByteArray(bytes.remaining())
                bytes.get(luma)
                Scan.read(luma, image.width, image.height, plane.rowStride)
            }
        } catch (e: IllegalStateException) {
            // Closed in the meantime.
            null
        } ?: return
        runOnUiThread {
            when {
                done -> Unit
                link.isEmpty() -> words.text = OTHER
                else -> {
                    done = true
                    Scan.found(link)
                    finish()
                }
            }
        }
    }

    private fun close() {
        camera?.close()
        camera = null
        reader?.close()
        reader = null
        thread?.quitSafely()
        thread = null
    }

    private companion object {
        const val TAG = "MandorScan"
        const val HINT = "Point the camera at the code that mandor status shows"
        const val OTHER = "This isn't Mandor's code. Run mandor status on the computer to see it"
    }
}
