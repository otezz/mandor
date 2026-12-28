package com.otezz.mandornative

import android.Manifest
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Bundle
import android.os.ParcelFileDescriptor
import android.provider.MediaStore
import java.io.File
import java.io.IOException

/** Taking a picture for a message. The Rust side (`src/shoot.rs`) opens it and gets the picture. */
object Shoot {
    private lateinit var app: Context

    /** Where the camera app writes the picture, until it is read. */
    val file get() = File(app.cacheDir, "shot.jpg")

    fun start(context: Context) {
        app = context
    }

    /** Gives this object to the Rust side. */
    external fun attach()

    external fun taken(picture: ByteArray)

    external fun failed(why: String)

    // From Rust, on any thread.
    fun open() {
        app.startActivity(Intent(app, ShootActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }
}

/** Nothing to see: it asks the phone's camera app, and goes when that has answered. */
class ShootActivity : Activity() {
    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        if (state != null) return
        // An app that names the permission can't ask the camera app without having it.
        if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            shoot()
        } else {
            requestPermissions(arrayOf(Manifest.permission.CAMERA), 1)
        }
    }

    override fun onRequestPermissionsResult(code: Int, names: Array<String>, results: IntArray) {
        when (results.firstOrNull()) {
            PackageManager.PERMISSION_GRANTED -> shoot()
            // The question was cut short.
            null -> finish()
            else -> fail("Allow the camera for this app in the phone's settings to take pictures.")
        }
    }

    private fun shoot() {
        Shoot.file.delete()
        val into = Uri.parse("content://$packageName.shot/shot.jpg")
        val ask = Intent(MediaStore.ACTION_IMAGE_CAPTURE)
            .putExtra(MediaStore.EXTRA_OUTPUT, into)
            .addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION or Intent.FLAG_GRANT_READ_URI_PERMISSION)
        ask.clipData = ClipData.newRawUri("", into)
        try {
            @Suppress("DEPRECATION")
            startActivityForResult(ask, 1)
        } catch (e: ActivityNotFoundException) {
            fail("This phone has no camera app.")
        }
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(code: Int, result: Int, data: Intent?) {
        val file = Shoot.file
        if (result == RESULT_OK) {
            try {
                Shoot.taken(file.readBytes())
            } catch (e: IOException) {
                Shoot.failed("The camera app gave no picture.")
            }
        }
        file.delete()
        finish()
    }

    private fun fail(why: String) {
        Shoot.failed(why)
        finish()
    }
}

/** Lets the camera app write that one file. */
class ShotProvider : ContentProvider() {
    override fun onCreate() = true

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor =
        ParcelFileDescriptor.open(Shoot.file, ParcelFileDescriptor.parseMode(mode))

    override fun getType(uri: Uri) = "image/jpeg"

    override fun query(uri: Uri, columns: Array<String>?, where: String?, values: Array<String>?, order: String?) = null

    override fun insert(uri: Uri, values: ContentValues?) = null

    override fun update(uri: Uri, values: ContentValues?, where: String?, with: Array<String>?) = 0

    override fun delete(uri: Uri, where: String?, values: Array<String>?) = 0
}
