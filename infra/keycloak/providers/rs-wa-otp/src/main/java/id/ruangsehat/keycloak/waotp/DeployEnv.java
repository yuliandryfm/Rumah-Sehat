package id.ruangsehat.keycloak.waotp;

/**
 * Lingkungan deploy menurut opsi SPI {@code deploy-env} (penjaga kode tetap lapis 2, ADR-032 butir 4, KEPUTUSAN-474).
 *
 * <p>Gagal-tertutup: hanya {@code local} dan {@code staging} yang ditulis persis (huruf kecil, tanpa spasi) mengizinkan
 * pengirim {@code static}. Nilai lain, kosong, atau tidak ada dibaca sebagai production.
 */
enum DeployEnv {
    LOCAL,
    STAGING,
    PRODUCTION;

    static DeployEnv parse(String value) {
        if ("local".equals(value)) {
            return LOCAL;
        }
        if ("staging".equals(value)) {
            return STAGING;
        }
        return PRODUCTION;
    }

    /** Pengirim {@code static} (kode tetap demo) hanya sah di {@code local} dan {@code staging} [USER] P32-6 A. */
    boolean allowsStaticSender() {
        return this != PRODUCTION;
    }
}
