package id.ruangsehat.keycloak.waotp;

import java.util.Set;

/**
 * Mode required action rs-wa-enroll untuk satu sesi autentikasi (ADR-032 butir 6 dan 7.3, KEPUTUSAN-759, KEPUTUSAN-799).
 * Ditetapkan sekali, saat Keycloak pertama kali mengevaluasi pemicu required action di sesi itu, dari keadaan yang hanya
 * dapat dibuat oleh token aksi email (execute-actions): aksi di sesi autentikasi (bukan aksi tingkat pengguna) dan
 * catatan {@code ACTION_TOKEN_USER} yang dipasang Keycloak sebelum token ditangani.
 *
 * <ul>
 *   <li>{@link #ACTIVATION}: tautan aktivasi/undangan memuat {@code UPDATE_PASSWORD} dan rs-wa-enroll, akun belum
 *       punya nomor terverifikasi dan tidak sedang pemulihan.
 *   <li>{@link #RECOVERY}: tautan pemulihan memuat rs-wa-enroll tanpa {@code UPDATE_PASSWORD}, dan akun sedang
 *       {@code rs_wa_reset_pending}; sesi wajib memasukkan password saat ini lebih dulu.
 *   <li>{@link #BLOCKED}: selain itu, termasuk sesi login biasa (cookie SSO, autentikasi ulang, atur ulang password)
 *       milik akun tanpa nomor terverifikasi atau yang sedang pemulihan: tidak ada yang dapat diikat, dan alur tidak
 *       pernah selesai (tidak ada sesi atau kode otorisasi baru).
 * </ul>
 */
enum EnrollMode {
    ACTIVATION,
    RECOVERY,
    BLOCKED;

    static final String UPDATE_PASSWORD = "UPDATE_PASSWORD";

    /**
     * Mode sesi, atau null bila rs-wa-enroll tidak berlaku (login biasa akun yang sudah punya nomor terverifikasi dan
     * tidak sedang pemulihan).
     *
     * @param actionTokenForUser catatan {@code ACTION_TOKEN_USER} sesi sama dengan ID pengguna
     * @param sessionActions aksi wajib di sesi autentikasi (bukan aksi tingkat pengguna)
     */
    static EnrollMode decide(boolean actionTokenForUser, Set<String> sessionActions, boolean enabled, boolean resetPending,
            boolean verified) {
        boolean link = actionTokenForUser && sessionActions.contains(RsWaEnrollActionFactory.ID);
        if (!link) {
            return verified && !resetPending ? null : BLOCKED;
        }
        if (!enabled) {
            return BLOCKED;
        }
        if (sessionActions.contains(UPDATE_PASSWORD)) {
            // KEPUTUSAN-759 (b): tautan aktivasi untuk akun yang sudah punya nomor ditolak; tautan berisi UPDATE_PASSWORD
            // untuk akun yang sedang pemulihan juga ditolak, karena pemulihan wajib password saat ini (butir 7.3).
            return !verified && !resetPending ? ACTIVATION : BLOCKED;
        }
        return resetPending ? RECOVERY : BLOCKED;
    }

    /** Nilai catatan sesi: mode dan ID pengguna yang menetapkannya. */
    String note(String userId) {
        return name() + ":" + userId;
    }

    /** Mode dari catatan sesi untuk pengguna ini; catatan rusak atau milik pengguna lain dibaca {@link #BLOCKED}. */
    static EnrollMode fromNote(String note, String userId) {
        if (note == null || userId == null) {
            return null;
        }
        for (EnrollMode m : values()) {
            if (note.equals(m.note(userId))) {
                return m;
            }
        }
        return BLOCKED;
    }
}
