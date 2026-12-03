package id.ruangsehat.keycloak.waotp;

import java.util.function.Function;

/**
 * Keadaan pengguna yang dibaca autentikator dari atribut Keycloak (ADR-032 butir 6 dan 7.3).
 *
 * <p>Hanya {@code rs_wa_phone} (terverifikasi) yang menjadi faktor dan penerima kode masuk. {@code
 * rs_wa_phone_pending} (belum terverifikasi) sengaja tidak pernah dibaca di sini: nomor itu hanya untuk
 * {@code purpose=enroll} di rs-wa-enroll ({@link #pendingPhone}, A32-T5).
 */
final class WaUser {
    static final String ATTR_PHONE = "rs_wa_phone";
    static final String ATTR_PHONE_PENDING = "rs_wa_phone_pending";
    static final String ATTR_RESET_PENDING = "rs_wa_reset_pending";
    /** Waktu nomor terikat lewat pemulihan (ISO-8601 UTC); ditulis rs-wa-enroll mode pemulihan (ADR-032 butir 7.3). */
    static final String ATTR_RECOVERY_BOUND_AT = "rs_wa_recovery_bound_at";

    /** Alasan gerbang menolak; hanya kelas, tanpa nilai atribut. */
    enum GateDecision {
        ALLOW,
        NOT_ENROLLED,
        RESET_PENDING
    }

    private WaUser() {}

    /** Nomor terverifikasi bentuk simpan, atau null bila tidak ada atau tidak sah (gagal-tertutup). */
    static String verifiedPhone(Function<String, String> firstAttribute) {
        String phone = firstAttribute.apply(ATTR_PHONE);
        return PhoneId.isStoredForm(phone) ? phone : null;
    }

    /**
     * Nomor belum terverifikasi bentuk simpan, atau null. Hanya dibaca rs-wa-enroll sebagai penerima {@code
     * purpose=enroll}; tidak pernah faktor, penerima kode masuk, atau dasar pencocokan (ADR-032 butir 6 invarian 1-4).
     */
    static String pendingPhone(Function<String, String> firstAttribute) {
        String phone = firstAttribute.apply(ATTR_PHONE_PENDING);
        return PhoneId.isStoredForm(phone) ? phone : null;
    }

    static boolean resetPending(Function<String, String> firstAttribute) {
        return firstAttribute.apply(ATTR_RESET_PENDING) != null;
    }

    /**
     * Penerima kode masuk {@code rs-wa-otp-form}: nomor terverifikasi, atau null bila pemulihan menunggu (ADR-032 butir
     * 7.3) atau nomor tidak ada atau tidak sah. Tanpa penerima kode tidak dikirim dan tidak ada kode yang dapat
     * diterima, juga bila gerbang rs-wa-gate terlewat karena salah susun alur (gagal-tertutup).
     */
    static String recipient(Function<String, String> firstAttribute) {
        return resetPending(firstAttribute) ? null : verifiedPhone(firstAttribute);
    }

    /**
     * Gerbang sesudah password (KEPUTUSAN-762): login hanya boleh lanjut ke faktor kedua bila nomor terverifikasi ada
     * dan tidak ada pemulihan yang menunggu (ADR-032 butir 7.3). Pemulihan didahulukan supaya alasannya tercatat.
     */
    static GateDecision gate(Function<String, String> firstAttribute) {
        if (resetPending(firstAttribute)) {
            return GateDecision.RESET_PENDING;
        }
        return verifiedPhone(firstAttribute) == null ? GateDecision.NOT_ENROLLED : GateDecision.ALLOW;
    }
}
