package id.ruangsehat.keycloak.waotp;

import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.security.SecureRandom;
import java.util.HexFormat;

/**
 * Logika OTP tanpa Keycloak (ADR-032 butir 3 dan 4; KEPUTUSAN-757, 760): kirim kode lewat relay, simpan catatan
 * tantangan, dan periksa kode. Autentikator hanya menerjemahkan hasilnya ke API Keycloak, jadi setiap cabang negatif
 * dapat diuji unit.
 */
final class OtpEngine {
    static final String NOTE_CHALLENGE = "rs-wa-otp.challenge";
    static final String NOTE_LAST_SENT = "rs-wa-otp.last-sent";
    private static final int NONCE_LEN = 16;

    /** Catatan sesi autentikasi; di Keycloak: {@code AuthenticationSessionModel} get/set/removeAuthNote. */
    interface Notes {
        String get(String key);

        void set(String key, String value);

        void remove(String key);
    }

    /**
     * Pengguna yang sedang login: realm Keycloak, ID pengguna, nomor terverifikasi (null bila tidak ada). Realm wajib
     * salah satu {@link WaRealm#SERVED} (relay menolak nilai lain, crates/otp-relay {@code REALMS}); realm ikut MAC,
     * sehingga tantangan satu realm tidak pernah lolos di realm lain.
     */
    record Subject(String realm, String accountRef, String recipient, Purpose purpose) {
        boolean valid() {
            return WaRealm.served(realm) && accountRef != null && ChallengeRecord.UUID.matcher(accountRef).matches()
                    && PhoneId.isStoredForm(recipient) && purpose != null;
        }

        @Override
        public String toString() {
            return "Subject[purpose=" + purpose + "]";
        }
    }

    /** Alasan internal kode tidak terkirim; hanya untuk event dan log, tidak pernah ke layar. */
    enum Unavailable {
        CONFIG_INVALID,
        SUBJECT_INVALID,
        RELAY_FAILED,
        RELAY_REJECTED,
        RELAY_RATE_LIMITED,
        RESPONSE_INVALID,
        UNKNOWN_KEY_ID,
        STATIC_IN_PRODUCTION
    }

    sealed interface SendResult permits Sent, Cooldown, NotSent {}

    /** Kode terkirim; {@code hint} empat digit terakhir nomor. */
    record Sent(String hint, long expiresInS) implements SendResult {}

    /** Jeda kirim ulang belum lewat; relay tidak dipanggil. */
    record Cooldown(long waitSeconds) implements SendResult {}

    record NotSent(Unavailable reason) implements SendResult {}

    enum Verify {
        /** Kode benar; catatan dihapus (tidak dapat dipakai ulang). */
        SUCCESS,
        /** Kode salah atau salah bentuk; percobaan tersisa. */
        WRONG,
        /** Kode salah yang kelima; catatan dihapus. */
        EXHAUSTED,
        /** Tidak ada tantangan aktif (belum kirim, sudah dipakai, rusak, atau kunci tidak dikenal lagi). */
        NO_CHALLENGE,
        /** Kedaluwarsa ({@code now >= exp}); catatan dihapus. */
        EXPIRED
    }

    private final WaOtpSettings.Parsed config;
    private final RelayClient relay;
    private final SecureRandom random;

    OtpEngine(WaOtpSettings.Parsed config, RelayClient relay, SecureRandom random) {
        this.config = config;
        this.relay = relay;
        this.random = random;
    }

    /**
     * Minta kode baru. Jeda kirim ulang dicek dulu dan dicatat sebelum relay dipanggil (klik ganda tidak memanggil
     * relay dua kali). Tantangan lama diganti hanya bila relay menerbitkan yang baru.
     */
    SendResult send(Subject s, Notes notes, String authSessionId, String tabId, long nowMillis) {
        if (!(config instanceof WaOtpSettings.Ok ok)) {
            return new NotSent(Unavailable.CONFIG_INVALID);
        }
        long wait = OtpPolicy.resendWaitMillis(parseLong(notes.get(NOTE_LAST_SENT)), nowMillis);
        if (wait > 0) {
            return new Cooldown((wait + 999) / 1000);
        }
        if (!s.valid()) {
            return new NotSent(Unavailable.SUBJECT_INVALID);
        }
        notes.set(NOTE_LAST_SENT, Long.toString(nowMillis));
        RelayClient.Response r = relay.create(idempotencyKey(authSessionId, tabId),
                new RelayClient.Request(s.realm(), s.accountRef(), s.recipient(), s.purpose()));
        return switch (r) {
            case RelayClient.Failed f -> {
                // Gagal sementara (jaringan, TLS, waktu habis, 5xx): kode tidak terkirim, jadi jeda dipendekkan agar
                // "Kirim ulang" dapat dicoba lagi sesudah OtpPolicy.RELAY_FAILED_COOLDOWN_MILLIS (K2 review 96090bc).
                notes.set(NOTE_LAST_SENT, Long.toString(nowMillis - OtpPolicy.RESEND_COOLDOWN_MILLIS
                        + OtpPolicy.RELAY_FAILED_COOLDOWN_MILLIS));
                yield new NotSent(Unavailable.RELAY_FAILED);
            }
            case RelayClient.Rejected x -> new NotSent(Unavailable.RELAY_REJECTED);
            case RelayClient.RateLimited x -> new NotSent(Unavailable.RELAY_RATE_LIMITED);
            case RelayClient.Issued i -> accept(ok.settings(), s, notes, i, nowMillis);
        };
    }

    private static SendResult accept(WaOtpSettings cfg, Subject s, Notes notes, RelayClient.Issued i, long now) {
        SenderMode mode = SenderMode.parse(i.senderMode());
        if (mode == null || i.challengeId() == null || !ChallengeRecord.UUID.matcher(i.challengeId()).matches()
                || i.salt().length != ChallengeRecord.SALT_LEN || i.mac().length != ChallengeRecord.MAC_LEN
                || i.expiresInS() <= 0 || i.expiresInS() > OtpPolicy.MAX_EXPIRES_IN_S
                || !PhoneId.hint(s.recipient()).equals(i.recipientHint())) {
            // expires_in_s 0 = sudah kedaluwarsa (KEPUTUSAN-757 b); petunjuk lain = jawaban untuk nomor lain.
            return new NotSent(Unavailable.RESPONSE_INVALID);
        }
        if (mode == SenderMode.STATIC && !cfg.deployEnv().allowsStaticSender()) {
            // Penjaga lapis 2 (ADR-032 butir 4): kode tetap tidak pernah diterima di production.
            return new NotSent(Unavailable.STATIC_IN_PRODUCTION);
        }
        if (!cfg.macKeys().containsKey(i.keyId())) {
            return new NotSent(Unavailable.UNKNOWN_KEY_ID);
        }
        ChallengeRecord rec = new ChallengeRecord(i.challengeId(), i.salt(), i.mac(), i.keyId(),
                now + i.expiresInS() * 1000L, 0, s.purpose());
        notes.set(NOTE_CHALLENGE, rec.encode());
        return new Sent(PhoneId.hint(s.recipient()), i.expiresInS());
    }

    /** Periksa kode. Perbandingan MAC waktu-konstan ({@link ChallengeMac#matches}). */
    Verify verify(Subject s, Notes notes, String input, long nowMillis) {
        ChallengeRecord rec = ChallengeRecord.decode(notes.get(NOTE_CHALLENGE));
        if (rec == null) {
            notes.remove(NOTE_CHALLENGE);
            return Verify.NO_CHALLENGE;
        }
        if (nowMillis >= rec.expiresAtMillis()) {
            notes.remove(NOTE_CHALLENGE);
            return Verify.EXPIRED;
        }
        byte[] key = config instanceof WaOtpSettings.Ok ok ? ok.settings().macKeys().get(rec.keyId()) : null;
        if (key == null || !s.valid() || rec.purpose() != s.purpose()) {
            notes.remove(NOTE_CHALLENGE);
            return Verify.NO_CHALLENGE;
        }
        String code = ChallengeMac.normalizeCode(input);
        ChallengeMac.Fields f = new ChallengeMac.Fields(rec.salt(), rec.challengeId(), s.realm(), s.accountRef(),
                s.purpose().wire(), s.recipient());
        if (code != null && ChallengeMac.matches(key, f, code, rec.mac())) {
            notes.remove(NOTE_CHALLENGE);
            return Verify.SUCCESS;
        }
        int failures = rec.failures() + 1;
        if (failures >= OtpPolicy.MAX_FAILURES_PER_CODE) {
            notes.remove(NOTE_CHALLENGE);
            return Verify.EXHAUSTED;
        }
        notes.set(NOTE_CHALLENGE, rec.withFailures(failures).encode());
        return Verify.WRONG;
    }

    /** Konfigurasi yang dipakai mesin ini (dibagi dengan {@link ReverseEngine}). */
    WaOtpSettings.Parsed config() {
        return config;
    }

    /** Klien relay yang dipakai mesin ini (dibagi dengan {@link ReverseEngine}). */
    RelayClient relay() {
        return relay;
    }

    /** Menutup klien relay (factory ditutup saat Keycloak berhenti atau provider dimuat ulang). */
    void close() {
        relay.close();
    }

    /** Ada tantangan aktif yang belum kedaluwarsa (untuk memutuskan kirim otomatis saat halaman dibuka). */
    static boolean hasActiveChallenge(Notes notes, long nowMillis) {
        ChallengeRecord rec = ChallengeRecord.decode(notes.get(NOTE_CHALLENGE));
        return rec != null && nowMillis < rec.expiresAtMillis();
    }

    /**
     * Kunci idempotensi KEPUTUSAN-760: SHA-256 atas ID sesi autentikasi, tab, dan nonce 16 byte CSPRNG, hex huruf kecil.
     * Nonce baru per kirim, jadi dua kirim di sesi yang sama (termasuk sesudah {@code resetFlow}) tidak pernah sama.
     */
    String idempotencyKey(String authSessionId, String tabId) {
        byte[] nonce = new byte[NONCE_LEN];
        random.nextBytes(nonce);
        try {
            MessageDigest d = MessageDigest.getInstance("SHA-256");
            for (byte[] part : new byte[][] {utf8(authSessionId), utf8(tabId), nonce}) {
                d.update(ByteBuffer.allocate(4).putInt(part.length).array());
                d.update(part);
            }
            return HexFormat.of().formatHex(d.digest());
        } catch (NoSuchAlgorithmException e) {
            throw new IllegalStateException("SHA-256 tidak tersedia", e);
        }
    }

    private static byte[] utf8(String s) {
        return (s == null ? "" : s).getBytes(StandardCharsets.UTF_8);
    }

    private static Long parseLong(String s) {
        if (s == null) {
            return null;
        }
        try {
            return Long.parseLong(s);
        } catch (NumberFormatException e) {
            // Catatan rusak: dianggap baru saja kirim (lebih ketat).
            return Long.MAX_VALUE;
        }
    }
}
