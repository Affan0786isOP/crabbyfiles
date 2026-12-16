package com.crabbyfiles.app

import java.io.DataInputStream
import java.io.OutputStream
import java.net.Socket
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.MessageDigest
import java.security.PrivateKey
import java.security.PublicKey
import java.security.spec.NamedParameterSpec
import java.security.spec.X509EncodedKeySpec
import javax.crypto.Cipher
import javax.crypto.KeyAgreement
import javax.crypto.Mac
import javax.crypto.spec.IvParameterSpec
import javax.crypto.spec.SecretKeySpec

/**
 * STALE — protocol v2. The desktop core moved to v3 (SPAKE2-style
 * PAKE over ristretto255 before the Noise handshake; see
 * `crates/core/src/nearby.rs` module docs and `docs/ANDROID.md`)
 * and rejects v2 peers. This file cannot pair with current
 * desktop builds until the PAKE is ported with a vetted
 * ristretto255 implementation; do not hand-roll the group
 * arithmetic here.
 *
 * Noise-style XXpsk0 handshake, ported 1:1 from
 * `crates/core/src/nearby.rs` (`SymmetricState`,
 * `initiator_handshake`, `responder_handshake`):
 *
 *   Noise_XXpsk0_25519_ChaChaPoly_SHA256, prologue "crabby-nearby-v2"
 *   -> psk, e
 *   <- e, ee, s, es
 *   -> s, se
 *
 * Each side's public identity rides as the encrypted payload of its
 * static-key message and is checked against the decrypted static
 * key. The 6-digit PIN is stretched (50k iterated SHA-256, see
 * [pinPsk]) and mixed as the PSK before the first message, so a
 * wrong PIN fails decrypting message 1 — before any file metadata
 * is exchanged. After Split(), frames are ChaCha20-Poly1305 sealed
 * with per-direction counter nonces (32 zero bits || u64 LE counter)
 * and the frame header as AAD.
 *
 * STATUS: skeleton, never compiled or run. Crypto goes through JCA:
 * ChaCha20-Poly1305 Cipher (API 28+), HMAC-SHA256, SHA-256, and
 * X25519 KeyAgreement. X25519 availability through JCA varies by
 * Android version/provider — TODO(verify): confirm on target
 * devices, otherwise port foundation's x25519 (crates/foundation/
 * src/crypto.rs) to Kotlin. Raw X25519 public keys are 32 bytes;
 * JCA needs X.509 SubjectPublicKeyInfo wrapping (prefix below).
 */
object NoiseCrypto {
    // DER prefix for an X25519 SubjectPublicKeyInfo (RFC 8410):
    // SEQUENCE { SEQUENCE { OID 1.3.101.110 }, BIT STRING 0x00 || key }
    private val X25519_SPKI_PREFIX = byteArrayOf(
        0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x6e, 0x03, 0x21, 0x00,
    )

    class Keypair(val privateKey: PrivateKey, val publicKey: ByteArray)

    fun generateKeypair(): Keypair {
        val generator = KeyPairGenerator.getInstance("X25519")
        generator.initialize(NamedParameterSpec("X25519"))
        val pair = generator.generateKeyPair()
        return Keypair(pair.private, rawPublicKey(pair.public))
    }

    /** Strip the SPKI wrapper, leaving the raw 32-byte key. */
    fun rawPublicKey(publicKey: PublicKey): ByteArray {
        val encoded = publicKey.encoded
        require(encoded.size == X25519_SPKI_PREFIX.size + 32) { "unexpected X25519 encoding" }
        return encoded.copyOfRange(X25519_SPKI_PREFIX.size, encoded.size)
    }

    fun dh(privateKey: PrivateKey, peerPublicRaw: ByteArray): ByteArray {
        val peer = KeyFactory.getInstance("X25519")
            .generatePublic(X509EncodedKeySpec(X25519_SPKI_PREFIX + peerPublicRaw))
        val agreement = KeyAgreement.getInstance("X25519")
        agreement.init(privateKey)
        agreement.doPhase(peer, true)
        val shared = agreement.generateSecret()
        // Core rejects small-order peer keys (all-zero shared secret).
        require(shared.any { it != 0.toByte() }) { "small-order peer public key" }
        return shared
    }

    fun hmacSha256(key: ByteArray, data: ByteArray): ByteArray {
        val mac = Mac.getInstance("HmacSHA256")
        mac.init(SecretKeySpec(key, "HmacSHA256"))
        return mac.doFinal(data)
    }

    /** ChaCha20-Poly1305 seal; output is ciphertext || 16-byte tag. */
    fun seal(key: ByteArray, nonceCounter: Long, plaintext: ByteArray, aad: ByteArray): ByteArray {
        val cipher = Cipher.getInstance("ChaCha20-Poly1305")
        cipher.init(
            Cipher.ENCRYPT_MODE,
            SecretKeySpec(key, "ChaCha20"),
            IvParameterSpec(noiseNonce(nonceCounter)),
        )
        cipher.updateAAD(aad)
        return cipher.doFinal(plaintext)
    }

    fun open(key: ByteArray, nonceCounter: Long, sealed: ByteArray, aad: ByteArray): ByteArray {
        val cipher = Cipher.getInstance("ChaCha20-Poly1305")
        cipher.init(
            Cipher.DECRYPT_MODE,
            SecretKeySpec(key, "ChaCha20"),
            IvParameterSpec(noiseNonce(nonceCounter)),
        )
        cipher.updateAAD(aad)
        return cipher.doFinal(sealed) // throws AEADBadTagException on tamper/wrong PIN
    }

    fun noiseNonce(counter: Long): ByteArray {
        val nonce = ByteArray(12)
        for (i in 0 until 8) nonce[4 + i] = (counter ushr (8 * i)).toByte()
        return nonce
    }
}

/** Stretch the PIN into the 32-byte PSK. Mirrors core `pin_psk`. */
fun pinPsk(pin: String): ByteArray {
    var state = Protocol.sha256(
        "crabby-nearby-pin-psk-v2:".toByteArray(Charsets.US_ASCII) +
            pin.toByteArray(Charsets.US_ASCII)
    )
    val pinBytes = pin.toByteArray(Charsets.US_ASCII)
    repeat(50_000) {
        val digest = MessageDigest.getInstance("SHA-256")
        digest.update(state)
        digest.update(pinBytes)
        state = digest.digest()
    }
    return state
}

/** Noise HKDF (spec section 4.3): HMAC chain, not RFC 5869 HKDF. */
private fun noiseHkdf(chainingKey: ByteArray, ikm: ByteArray, outputs: Int): List<ByteArray> {
    val tempKey = NoiseCrypto.hmacSha256(chainingKey, ikm)
    val out = ArrayList<ByteArray>(outputs)
    var previous = ByteArray(0)
    for (i in 1..outputs) {
        val value = NoiseCrypto.hmacSha256(tempKey, previous + byteArrayOf(i.toByte()))
        out += value
        previous = value
    }
    return out
}

private class SymmetricState(psk: ByteArray) {
    private var ck: ByteArray
    private var h: ByteArray
    private var k: ByteArray? = null
    private var n: Long = 0

    init {
        // Protocol name is longer than the hash, so h = SHA256(name).
        h = Protocol.sha256("Noise_XXpsk0_25519_ChaChaPoly_SHA256".toByteArray(Charsets.US_ASCII))
        ck = h
        mixHash("crabby-nearby-v2".toByteArray(Charsets.US_ASCII)) // prologue
        mixKeyAndHash(psk) // XXpsk0: PSK mixed before the first message
    }

    fun mixHash(data: ByteArray) {
        val digest = MessageDigest.getInstance("SHA-256")
        digest.update(h)
        digest.update(data)
        h = digest.digest()
    }

    fun mixKey(ikm: ByteArray) {
        val out = noiseHkdf(ck, ikm, 2)
        ck = out[0]
        k = out[1]
        n = 0
    }

    private fun mixKeyAndHash(ikm: ByteArray) {
        val out = noiseHkdf(ck, ikm, 3)
        ck = out[0]
        mixHash(out[1])
        k = out[2]
        n = 0
    }

    fun encryptAndHash(plaintext: ByteArray): ByteArray {
        val key = k
        val ciphertext = if (key != null) {
            NoiseCrypto.seal(key, n++, plaintext, h)
        } else {
            plaintext
        }
        mixHash(ciphertext)
        return ciphertext
    }

    fun decryptAndHash(ciphertext: ByteArray): ByteArray {
        val key = k
        val plaintext = if (key != null) {
            NoiseCrypto.open(key, n++, ciphertext, h)
        } else {
            ciphertext
        }
        mixHash(ciphertext)
        return plaintext
    }

    /** Split(): (initiator->responder, responder->initiator, transcript hash). */
    fun split(): Triple<ByteArray, ByteArray, ByteArray> {
        val out = noiseHkdf(ck, ByteArray(0), 2)
        return Triple(out[0], out[1], h)
    }
}

/** This device: public identity plus the static secret proving it. */
class LocalIdentity(val device: DeviceIdentity, val keypair: NoiseCrypto.Keypair) {
    companion object {
        fun generate(name: String): LocalIdentity {
            val keypair = NoiseCrypto.generateKeypair()
            return LocalIdentity(DeviceIdentity.of(name, keypair.publicKey), keypair)
        }
        // TODO: persistence. Desktop stores the raw secret hex in a
        // 0600 file (nearby-identity.key) so the fingerprint is
        // stable. Android equivalent: generate the static keypair
        // inside AndroidKeyStore (non-exportable) if X25519 is
        // supported there, else wrap the PKCS#8 private key with a
        // Keystore AES-GCM key and store the blob in filesDir.
        // Never store the raw secret unencrypted.
    }
}

/** Established encrypted channel; peer identity was authenticated. */
class SecureChannel(
    private val socket: Socket,
    private val sendKey: ByteArray,
    private val recvKey: ByteArray,
    val remoteStatic: ByteArray,
    val remoteIdentity: DeviceIdentity,
    val handshakeHash: ByteArray,
) {
    private val input = DataInputStream(socket.getInputStream())
    private val output: OutputStream = socket.getOutputStream()
    private var sendCounter = 0L
    private var recvCounter = 0L

    private fun frameAad(kind: Byte, ciphertextLen: Int): ByteArray = byteArrayOf(
        Protocol.PROTOCOL_VERSION, kind,
        (ciphertextLen ushr 24).toByte(), (ciphertextLen ushr 16).toByte(),
        (ciphertextLen ushr 8).toByte(), ciphertextLen.toByte(),
    )

    fun sendFrame(kind: Byte, payload: ByteArray) {
        val sealed = NoiseCrypto.seal(sendKey, sendCounter++, payload, frameAad(kind, payload.size + 16))
        Protocol.writeRawFrame(output, kind, sealed)
    }

    fun recvFrame(): Pair<Byte, ByteArray> {
        val (kind, sealed) = Protocol.readRawFrame(input)
        val payload = NoiseCrypto.open(recvKey, recvCounter++, sealed, frameAad(kind, sealed.size))
        return kind to payload
    }
}

/** Sender side: -> psk, e / <- e, ee, s, es / -> s, se. */
fun initiatorHandshake(socket: Socket, local: LocalIdentity, pin: String): SecureChannel {
    val input = DataInputStream(socket.getInputStream())
    val output = socket.getOutputStream()
    val state = SymmetricState(pinPsk(pin))
    val ephemeral = NoiseCrypto.generateKeypair()

    // -> psk, e
    state.mixHash(ephemeral.publicKey)
    state.mixKey(ephemeral.publicKey) // PSK patterns also MixKey the ephemeral
    Protocol.writeRawFrame(
        output, Protocol.FRAME_HANDSHAKE_1,
        ephemeral.publicKey + state.encryptAndHash(ByteArray(0)),
    )

    // <- e, ee, s, es
    val (kind2, msg2) = Protocol.readRawFrame(input)
    if (kind2 == Protocol.FRAME_REJECT) throw NearbyRejected()
    require(kind2 == Protocol.FRAME_HANDSHAKE_2 && msg2.size >= 32 + 48 + 16) {
        "unexpected handshake message"
    }
    val rePublic = msg2.copyOfRange(0, 32)
    state.mixHash(rePublic)
    state.mixKey(rePublic)
    state.mixKey(NoiseCrypto.dh(ephemeral.privateKey, rePublic)) // ee
    val rsPublic = state.decryptAndHash(msg2.copyOfRange(32, 80))
    require(rsPublic.size == 32) { "bad static key" }
    state.mixKey(NoiseCrypto.dh(ephemeral.privateKey, rsPublic)) // es
    val (remoteIdentity, _) = DeviceIdentity.decode(state.decryptAndHash(msg2.copyOfRange(80, msg2.size)))
    require(remoteIdentity.publicKey.contentEquals(rsPublic)) {
        "identity does not match static key"
    }

    // -> s, se
    var msg3 = state.encryptAndHash(local.keypair.publicKey)
    state.mixKey(NoiseCrypto.dh(local.keypair.privateKey, rePublic)) // se
    msg3 += state.encryptAndHash(local.device.encode())
    Protocol.writeRawFrame(output, Protocol.FRAME_HANDSHAKE_3, msg3)

    val (sendKey, recvKey, handshakeHash) = state.split()
    return SecureChannel(socket, sendKey, recvKey, rsPublic, remoteIdentity, handshakeHash)
}

/**
 * Receiver side. A wrong PIN fails while decrypting message 1,
 * before any metadata is exchanged. On failure a plaintext REJECT
 * frame is sent best-effort so the sender learns it was refused
 * instead of seeing a bare EOF (carries no other information).
 */
fun responderHandshake(socket: Socket, local: LocalIdentity, pin: String): SecureChannel {
    try {
        return responderHandshakeInner(socket, local, pin)
    } catch (e: Exception) {
        runCatching { Protocol.writeRawFrame(socket.getOutputStream(), Protocol.FRAME_REJECT, ByteArray(0)) }
        throw e
    }
}

private fun responderHandshakeInner(socket: Socket, local: LocalIdentity, pin: String): SecureChannel {
    val input = DataInputStream(socket.getInputStream())
    val output = socket.getOutputStream()
    val state = SymmetricState(pinPsk(pin))

    // <- psk, e
    val (kind1, msg1) = Protocol.readRawFrame(input)
    require(kind1 == Protocol.FRAME_HANDSHAKE_1 && msg1.size == 32 + 16) {
        "unexpected handshake message"
    }
    val rePublic = msg1.copyOfRange(0, 32)
    state.mixHash(rePublic)
    state.mixKey(rePublic)
    state.decryptAndHash(msg1.copyOfRange(32, msg1.size)) // verifies the PIN

    // -> e, ee, s, es
    val ephemeral = NoiseCrypto.generateKeypair()
    state.mixHash(ephemeral.publicKey)
    state.mixKey(ephemeral.publicKey)
    state.mixKey(NoiseCrypto.dh(ephemeral.privateKey, rePublic)) // ee
    var msg2 = ephemeral.publicKey + state.encryptAndHash(local.keypair.publicKey)
    state.mixKey(NoiseCrypto.dh(local.keypair.privateKey, rePublic)) // es
    msg2 += state.encryptAndHash(local.device.encode())
    Protocol.writeRawFrame(output, Protocol.FRAME_HANDSHAKE_2, msg2)

    // <- s, se
    val (kind3, msg3) = Protocol.readRawFrame(input)
    require(kind3 == Protocol.FRAME_HANDSHAKE_3 && msg3.size >= 48 + 16) {
        "unexpected handshake message"
    }
    val rsPublic = state.decryptAndHash(msg3.copyOfRange(0, 48))
    require(rsPublic.size == 32) { "bad static key" }
    state.mixKey(NoiseCrypto.dh(ephemeral.privateKey, rsPublic)) // se
    val (remoteIdentity, _) = DeviceIdentity.decode(state.decryptAndHash(msg3.copyOfRange(48, msg3.size)))
    require(remoteIdentity.publicKey.contentEquals(rsPublic)) {
        "identity does not match static key"
    }

    val (recvKey, sendKey, handshakeHash) = state.split()
    return SecureChannel(socket, sendKey, recvKey, rsPublic, remoteIdentity, handshakeHash)
}

class NearbyRejected : Exception("transfer rejected by receiver")
