package id.ruangsehat.keycloak.waotp;

import java.util.Locale;
import java.util.Set;

/**
 * Realm yang dilayani provider dan konfigurasi per realm (CR-048 B48-T2, KEPUTUSAN-1340, KEPUTUSAN-1341).
 *
 * <p>Realm dilayani (B48-T4/EN-17 menambah {@code nakes}, kode pemulihan wajib): daftar tertutup yang sama dengan {@code otp-relay} ({@code crates/otp-relay} {@code REALMS}).
 * Realm lain (termasuk {@code admin} sampai B48-T3 realm itu, TD-450) gagal-tertutup: subjek tidak sah, tidak ada kode
 * dikirim atau diterima. Parameter kode (umur, salah per kode, jeda kirim ulang) sama untuk semua realm (KEPUTUSAN-463,
 * CR-048 §1); yang berbeda per realm hanya mode kode pemulihan, dibaca dari atribut realm {@value #ATTR_RECOVERY_CODES}
 * di berkas realm sebagai kode.
 */
final class WaRealm {
    /** Realm yang dilayani; urutan tidak bermakna. */
    static final Set<String> SERVED = Set.of("korporat", "pasien", "nakes");
    /** Atribut realm mode kode pemulihan (Q48-2, KEPUTUSAN-664). */
    static final String ATTR_RECOVERY_CODES = "rs-wa-recovery-codes";

    private WaRealm() {}

    static boolean served(String realm) {
        return realm != null && SERVED.contains(realm);
    }

    /**
     * Mode kode pemulihan sesudah nomor pertama terikat (ADR-032 butir 7.1, Q48-2 = B: opsional untuk pasien dan HR,
     * wajib untuk staf).
     */
    enum RecoveryCodes {
        /** Tidak ditawarkan. */
        OFF,
        /** Ditawarkan, boleh dilewati (pasien, HR). */
        OPTIONAL,
        /** Ditawarkan tanpa pilihan lewati (staf; realm staf belum beralih, TD-450). */
        REQUIRED;

        /**
         * Mode dari nilai atribut realm dan keadaan aksi bawaan {@code CONFIGURE_RECOVERY_AUTHN_CODES}.
         *
         * <ul>
         *   <li>atribut tidak ada: perilaku sebelum B48-T2 (ditawarkan opsional bila aksi aktif), supaya realm yang belum
         *       diimpor ulang tidak berubah perilaku;
         *   <li>{@code off}: tidak ditawarkan; {@code optional}: opsional bila aksi aktif, selain itu tidak ditawarkan;
         *   <li>{@code required}: wajib; nilai lain yang tidak dikenal juga dibaca wajib (gagal-tertutup ke yang lebih
         *       ketat). Aksi yang mati pada mode wajib adalah salah konfigurasi yang ditolak test statis realm.
         * </ul>
         */
        static RecoveryCodes parse(String value, boolean actionEnabled) {
            if (value == null) {
                return actionEnabled ? OPTIONAL : OFF;
            }
            switch (value.trim().toLowerCase(Locale.ROOT)) {
                case "off":
                    return OFF;
                case "optional":
                    return actionEnabled ? OPTIONAL : OFF;
                default:
                    return REQUIRED;
            }
        }
    }
}
