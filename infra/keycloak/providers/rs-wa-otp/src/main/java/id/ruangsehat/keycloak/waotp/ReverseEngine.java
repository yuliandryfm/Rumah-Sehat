package id.ruangsehat.keycloak.waotp;

import java.net.URLEncoder;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.security.SecureRandom;
import java.util.HexFormat;

/**
 * Logika reverse OTP tanpa Keycloak (ADR-037, CR-062): minta tantangan ke relay, simpan catatan, periksa status, dan
 * susun teks pesan serta tautan {@code wa.me}. Token tidak pernah ditulis ke halaman sebagai teks; hanya ke {@code href}
 * tautan (ADR-037 butir 3a, {@code [USER]} 2026-12-19 10:18). Nomor pengirim wajib sama dengan nomor terdaftar; relay
 * yang mencocokkan, dan Keycloak hanya menerima {@code verified} dengan bukti MAC yang sah.
 */
final class ReverseEngine {
    static final String NOTE = "rs-wa-rv.challenge";
    static final String NOTE_LAST_START = "rs-wa-rv.last-start";
    /** Jeda "Buat kode baru" (ADR-037 butir 9). */
    static final long RESTART_COOLDOWN_MILLIS = 30_000L;
    /** Awalan bidang kode pada bukti (relay {@code reverse::PROOF_PREFIX}). */
    static final String PROOF_PREFIX = "rv1:";

    sealed interface Start permits Started, Cooldown, NotStarted {}

    record Started(ReverseRecord record) implements Start {}

    record Cooldown(long waitSeconds) implements Start {}

    record NotStarted(OtpEngine.Unavailable reason) implements Start {}

    enum Check {
        /** Bukti sah; catatan dihapus. */
        VERIFIED,
        /** Belum ada pesan yang cocok. */
        PENDING,
        /** Pesan datang dari nomor lain; catatan dihapus. Dihitung kegagalan. */
        MISMATCH,
        /** Kedaluwarsa, diganti, terlalu banyak pemeriksaan, atau tidak dikenal relay; catatan dihapus. */
        CLOSED,
        /** Relay menjawab verified tanpa bukti yang sah; catatan dihapus. Dihitung kegagalan. */
        PROOF_INVALID,
        /** Tidak ada catatan. */
        NO_CHALLENGE,
        /** Relay tidak dapat dihubungi; catatan tetap. */
        RELAY_FAILED
    }

    private final WaOtpSettings.Parsed config;
    private final ReverseSettings.Parsed reverse;
    private final RelayClient relay;
    private final SecureRandom random;

    ReverseEngine(WaOtpSettings.Parsed config, ReverseSettings.Parsed reverse, RelayClient relay, SecureRandom random) {
        this.config = config;
        this.reverse = reverse;
        this.relay = relay;
        this.random = random;
    }

    /** Mode reverse dipilih dan sah. Konfigurasi mode yang tidak sah juga dianggap reverse supaya gagal-tertutup. */
    boolean enabled() {
        return !(reverse instanceof ReverseSettings.Ok ok) || ok.settings().mode() == ReverseSettings.Mode.REVERSE;
    }

    /** Nomor bisnis untuk tautan, atau null. */
    String businessNumber() {
        return reverse instanceof ReverseSettings.Ok ok ? ok.settings().businessNumber() : null;
    }

    DeployEnv deployEnv() {
        if (config instanceof WaOtpSettings.Ok ok) {
            return ok.settings().deployEnv();
        }
        return config instanceof WaOtpSettings.Invalid inv ? inv.deployEnv() : DeployEnv.PRODUCTION;
    }

    /** Tantangan aktif yang belum kedaluwarsa, atau null. */
    static ReverseRecord active(OtpEngine.Notes notes, long now) {
        ReverseRecord r = ReverseRecord.decode(notes.get(NOTE));
        return r != null && now < r.expiresAtMillis() ? r : null;
    }

    /** Tantangan baru; jeda dicek dan dicatat sebelum relay dipanggil. Tantangan lama diganti hanya bila berhasil. */
    Start start(OtpEngine.Subject s, OtpEngine.Notes notes, long now) {
        if (!(config instanceof WaOtpSettings.Ok ok) || !(reverse instanceof ReverseSettings.Ok)) {
            return new NotStarted(OtpEngine.Unavailable.CONFIG_INVALID);
        }
        long wait = waitMillis(notes.get(NOTE_LAST_START), now);
        if (wait > 0) {
            return new Cooldown((wait + 999) / 1000);
        }
        if (!s.valid()) {
            return new NotStarted(OtpEngine.Unavailable.SUBJECT_INVALID);
        }
        notes.set(NOTE_LAST_START, Long.toString(now));
        byte[] binding = new byte[ReverseRecord.BINDING_LEN];
        random.nextBytes(binding);
        RelayClient.ReverseResponse r = relay.createReverse(new RelayClient.ReverseRequest(s.realm(), s.accountRef(),
                s.recipient(), s.purpose(), HexFormat.of().formatHex(sha256(binding))));
        return switch (r) {
            case RelayClient.Failed f -> {
                notes.set(NOTE_LAST_START, Long.toString(now - RESTART_COOLDOWN_MILLIS + OtpPolicy.RELAY_FAILED_COOLDOWN_MILLIS));
                yield new NotStarted(OtpEngine.Unavailable.RELAY_FAILED);
            }
            case RelayClient.Rejected x -> new NotStarted(OtpEngine.Unavailable.RELAY_REJECTED);
            case RelayClient.RateLimited x -> new NotStarted(OtpEngine.Unavailable.RELAY_RATE_LIMITED);
            case RelayClient.ReverseIssued i -> accept(ok.settings(), s, notes, i, binding, now);
        };
    }

    private Start accept(WaOtpSettings cfg, OtpEngine.Subject s, OtpEngine.Notes notes, RelayClient.ReverseIssued i,
            byte[] binding, long now) {
        boolean simulator = "simulator".equals(i.inboundMode());
        if (i.challengeId() == null || !ChallengeRecord.UUID.matcher(i.challengeId()).matches() || i.token() == null
                || !ReverseRecord.TOKEN.matcher(i.token()).matches() || i.salt().length != ChallengeRecord.SALT_LEN
                || i.expiresInS() <= 0 || i.expiresInS() > OtpPolicy.MAX_EXPIRES_IN_S
                || !PhoneId.hint(s.recipient()).equals(i.senderHint())
                || !(simulator || "provider".equals(i.inboundMode()))) {
            return new NotStarted(OtpEngine.Unavailable.RESPONSE_INVALID);
        }
        if (simulator && !cfg.deployEnv().allowsStaticSender()) {
            // Penjaga lapis 2 (ADR-037 butir 7): simulator tidak pernah diterima di production.
            return new NotStarted(OtpEngine.Unavailable.STATIC_IN_PRODUCTION);
        }
        if (!cfg.macKeys().containsKey(i.keyId())) {
            return new NotStarted(OtpEngine.Unavailable.UNKNOWN_KEY_ID);
        }
        ReverseRecord rec = new ReverseRecord(i.challengeId(), i.token(), i.salt(), binding, i.keyId(),
                now + i.expiresInS() * 1000L, s.purpose(), simulator);
        notes.set(NOTE, rec.encode());
        return new Started(rec);
    }

    /** Periksa status di relay. Hanya {@code verified} dengan bukti MAC yang cocok dengan subjek ini yang lolos. */
    Check check(OtpEngine.Subject s, OtpEngine.Notes notes, long now) {
        ReverseRecord rec = ReverseRecord.decode(notes.get(NOTE));
        if (rec == null) {
            notes.remove(NOTE);
            return Check.NO_CHALLENGE;
        }
        if (!s.valid() || rec.purpose() != s.purpose() || !(config instanceof WaOtpSettings.Ok ok)) {
            notes.remove(NOTE);
            return Check.NO_CHALLENGE;
        }
        RelayClient.StatusResponse r = relay.status(rec.challengeId(), rec.bindingHex());
        return switch (r) {
            case RelayClient.Failed f -> {
                if (now >= rec.expiresAtMillis()) {
                    notes.remove(NOTE);
                    yield Check.CLOSED;
                }
                yield Check.RELAY_FAILED;
            }
            case RelayClient.Pending p -> {
                if (now >= rec.expiresAtMillis()) {
                    notes.remove(NOTE);
                    yield Check.CLOSED;
                }
                yield Check.PENDING;
            }
            case RelayClient.Closed c -> {
                notes.remove(NOTE);
                yield "mismatch".equals(c.reason()) ? Check.MISMATCH : Check.CLOSED;
            }
            case RelayClient.Verified v -> {
                notes.remove(NOTE);
                if (now >= rec.expiresAtMillis()) {
                    // Pertahanan berlapis (TD-771): relay sudah menolak tantangan kedaluwarsa; jawaban verified yang
                    // tiba sesudah umur catatan sesi habis tetap tidak diterima (gagal-tertutup, tanpa dihitung gagal).
                    yield Check.CLOSED;
                }
                byte[] key = ok.settings().macKeys().get(v.keyId());
                ChallengeMac.Fields f = new ChallengeMac.Fields(rec.salt(), rec.challengeId(), s.realm(), s.accountRef(),
                        s.purpose().wire(), s.recipient());
                yield key != null && rec.keyId().equals(v.keyId())
                        && ChallengeMac.matches(key, f, PROOF_PREFIX + rec.token(), v.proof())
                        ? Check.VERIFIED : Check.PROOF_INVALID;
            }
        };
    }

    /** Menghapus catatan tantangan (buat kode baru, terkunci). */
    static void clear(OtpEngine.Notes notes) {
        notes.remove(NOTE);
    }

    /**
     * Panel simulator demo (ADR-037 butir 7): teks kosong = pesan terisi yang benar disusun dari catatan sesi.
     * Hanya bila catatan menyatakan simulator dan lingkungan {@code local}/{@code staging}; selain itu false tanpa
     * memanggil relay.
     */
    boolean simulate(OtpEngine.Notes notes, String realm, String sender, String customText, long now) {
        ReverseRecord rec = active(notes, now);
        if (rec == null || !rec.simulator() || !deployEnv().allowsStaticSender() || sender == null
                || sender.length() > 32) {
            return false;
        }
        String text = customText == null || customText.isBlank() ? message(rec.purpose(), realm, rec.token()) : customText;
        if (text.length() > 1024) {
            return false;
        }
        return relay.simulate(sender, text);
    }

    /** Teks pesan terisi (ADR-037 butir 3; teks final menunggu persetujuan user). */
    static String message(Purpose purpose, String realm, String token) {
        String app = "korporat".equals(realm) ? "Ruang Sehat Korporat" : "aplikasi Ruang Sehat";
        String what = switch (purpose) {
            case RESET -> "sedang mengatur ulang password " + app;
            case ENROLL -> "sedang mendaftarkan nomor WhatsApp ini di " + app;
            default -> "sedang masuk ke " + app;
        };
        return "Kode verifikasi Ruang Sehat: " + token + "\nSaya sendiri yang " + what
                + ". Jangan kirim pesan ini atas permintaan orang lain.";
    }

    /** Tautan click to chat: {@code https://wa.me/<nomor>?text=<pesan ter-URL-encode>}; null bila nomor tidak ada. */
    static String link(String businessNumber, String message) {
        if (businessNumber == null || !ReverseSettings.BUSINESS_NUMBER.matcher(businessNumber).matches()) {
            return null;
        }
        // URLEncoder memakai bentuk formulir (spasi menjadi +); %20 dipakai agar teks di WhatsApp tetap berspasi.
        return "https://wa.me/" + businessNumber + "?text="
                + URLEncoder.encode(message, StandardCharsets.UTF_8).replace("+", "%20");
    }

    private static long waitMillis(String last, long now) {
        if (last == null) {
            return 0;
        }
        long t;
        try {
            t = Long.parseLong(last);
        } catch (NumberFormatException e) {
            return RESTART_COOLDOWN_MILLIS;
        }
        if (t > now) {
            return RESTART_COOLDOWN_MILLIS;
        }
        return Math.max(0, t + RESTART_COOLDOWN_MILLIS - now);
    }

    private static byte[] sha256(byte[] b) {
        try {
            return MessageDigest.getInstance("SHA-256").digest(b);
        } catch (NoSuchAlgorithmException e) {
            throw new IllegalStateException("SHA-256 tidak tersedia", e);
        }
    }
}
