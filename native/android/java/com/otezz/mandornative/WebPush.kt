package com.otezz.mandornative

import java.math.BigInteger
import java.security.GeneralSecurityException
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.PrivateKey
import java.security.PublicKey
import java.security.SecureRandom
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec
import java.security.spec.PKCS8EncodedKeySpec
import java.security.spec.X509EncodedKeySpec
import javax.crypto.Cipher
import javax.crypto.KeyAgreement
import javax.crypto.Mac
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

/** The receiving side of Web Push message encryption (RFC 8291, aes128gcm). */
object WebPush {
    /** P-256 key pair and auth secret; [publicRaw] is the 65-byte uncompressed point sent as p256dh. */
    class Keys(val privateKey: PrivateKey, val publicRaw: ByteArray, val auth: ByteArray)

    // DER SubjectPublicKeyInfo header for an uncompressed P-256 point, so any provider can load a raw key.
    private val P256_SPKI_PREFIX = hex("3059301306072a8648ce3d020106082a8648ce3d030107034200")
    private const val POINT_SIZE = 65
    private const val HEADER_SIZE = 21

    fun generate(): Keys {
        val gen = KeyPairGenerator.getInstance("EC")
        gen.initialize(ECGenParameterSpec("secp256r1"))
        val kp = gen.generateKeyPair()
        val auth = ByteArray(16).also { SecureRandom().nextBytes(it) }
        return Keys(kp.private, rawPublic(kp.public as ECPublicKey), auth)
    }

    fun rawPublic(key: ECPublicKey): ByteArray =
        byteArrayOf(4) + unsigned32(key.w.affineX) + unsigned32(key.w.affineY)

    fun publicKey(raw: ByteArray): PublicKey {
        if (raw.size != POINT_SIZE || raw[0] != 4.toByte()) throw GeneralSecurityException("Not an uncompressed P-256 point")
        return KeyFactory.getInstance("EC").generatePublic(X509EncodedKeySpec(P256_SPKI_PREFIX + raw))
    }

    fun privateKey(pkcs8: ByteArray): PrivateKey =
        KeyFactory.getInstance("EC").generatePrivate(PKCS8EncodedKeySpec(pkcs8))

    /** Decrypts a single-record aes128gcm push message body. */
    fun decrypt(body: ByteArray, keys: Keys): ByteArray {
        if (body.size < HEADER_SIZE) throw GeneralSecurityException("Message too short")
        val salt = body.copyOfRange(0, 16)
        val idLen = body[20].toInt() and 0xff
        val start = HEADER_SIZE + idLen
        if (idLen != POINT_SIZE || body.size <= start) throw GeneralSecurityException("Bad header")
        val serverPublic = body.copyOfRange(HEADER_SIZE, start)

        val agreement = KeyAgreement.getInstance("ECDH")
        agreement.init(keys.privateKey)
        agreement.doPhase(publicKey(serverPublic), true)
        val ecdh = agreement.generateSecret()

        val ikm = hkdf(keys.auth, ecdh, "WebPush: info\u0000".toByteArray() + keys.publicRaw + serverPublic, 32)
        val cek = hkdf(salt, ikm, "Content-Encoding: aes128gcm\u0000".toByteArray(), 16)
        val nonce = hkdf(salt, ikm, "Content-Encoding: nonce\u0000".toByteArray(), 12)

        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, SecretKeySpec(cek, "AES"), GCMParameterSpec(128, nonce))
        val padded = cipher.doFinal(body, start, body.size - start)
        var end = padded.size - 1
        while (end >= 0 && padded[end] == 0.toByte()) end--
        // 2 marks the last record; a multi-record message would need a larger record size than pushes use.
        if (end < 0 || padded[end] != 2.toByte()) throw GeneralSecurityException("Bad padding")
        return padded.copyOf(end)
    }

    private fun hkdf(salt: ByteArray, ikm: ByteArray, info: ByteArray, length: Int): ByteArray {
        val prk = hmac(salt, ikm)
        return hmac(prk, info + 1.toByte()).copyOf(length)
    }

    private fun hmac(key: ByteArray, data: ByteArray): ByteArray {
        val mac = Mac.getInstance("HmacSHA256")
        mac.init(SecretKeySpec(key, "HmacSHA256"))
        return mac.doFinal(data)
    }

    private fun unsigned32(n: BigInteger): ByteArray {
        val b = n.toByteArray()
        return when {
            b.size == 32 -> b
            b.size > 32 -> b.copyOfRange(b.size - 32, b.size)
            else -> ByteArray(32 - b.size) + b
        }
    }

    private fun hex(s: String) = ByteArray(s.length / 2) { s.substring(it * 2, it * 2 + 2).toInt(16).toByte() }
}
