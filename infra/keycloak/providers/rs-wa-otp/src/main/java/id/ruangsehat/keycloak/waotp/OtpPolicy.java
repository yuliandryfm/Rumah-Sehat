package id.ruangsehat.keycloak.waotp;

import java.time.Duration;

/** Parameter OTP di sisi Keycloak (ADR-032 butir 3 dan 5, KEPUTUSAN-463). */
final class OtpPolicy {
    /** Kode salah per tantangan; yang kelima membatalkan tantangan. */
    static final int MAX_FAILURES_PER_CODE = 5;
    /** Jeda kirim ulang, dicek sebelum relay dipanggil. */
    static final long RESEND_COOLDOWN_MILLIS = 60_000L;
    /**
     * Jeda sesudah relay gagal sementara (tanpa jawaban sah): kode tidak terkirim, jadi kirim ulang boleh lebih cepat,
     * tetapi tetap tidak beruntun (klik ganda). Ditolak (422) dan batas laju (429) tetap memakai jeda penuh.
     */
    static final long RELAY_FAILED_COOLDOWN_MILLIS = 5_000L;
    /** Batas waktu Keycloak ke relay, dari sambung sampai badan jawaban. */
    static final Duration RELAY_TIMEOUT = Duration.ofSeconds(7);
    /** Umur kode maksimum yang diterima dari relay (detik). */
    static final long MAX_EXPIRES_IN_S = 300L;
    /** Bahasa pesan kode; hanya {@code id} (ADR-032 butir 3). */
    static final String LOCALE = "id";
    /** Kategori referensi brute force (KEPUTUSAN-761): kode salah menambah hitungan gagal primer dan sekunder. */
    static final String REFERENCE_CATEGORY = "otp";
    /**
     * B1 ({@code [USER]} Telegram 2026-12-03 15:00 "A", P32-10, KEPUTUSAN-836): sesudah nomor terikat lewat pemulihan
     * (ADR-032 butir 7.3), atur ulang password ditolak penjaga mode reset selama jangka ini, supaya pemegang kotak surat
     * yang baru memulihkan nomor tidak langsung mengganti password juga.
     */
    static final Duration RECOVERY_RESET_BLOCK = Duration.ofDays(7);

    private OtpPolicy() {}

    /** Sisa jeda kirim ulang (ms), 0 bila boleh kirim. {@code lastSentMillis} null = belum pernah kirim di sesi ini. */
    static long resendWaitMillis(Long lastSentMillis, long nowMillis) {
        if (lastSentMillis == null) {
            return 0;
        }
        if (lastSentMillis > nowMillis) {
            // Jam mundur dihitung sebagai baru saja kirim: lebih ketat, tidak membuka kirim ulang beruntun.
            return RESEND_COOLDOWN_MILLIS;
        }
        return Math.max(0, lastSentMillis + RESEND_COOLDOWN_MILLIS - nowMillis);
    }
}
