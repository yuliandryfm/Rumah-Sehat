package id.ruangsehat.keycloak.waotp;

import java.util.function.Function;
import java.util.regex.Pattern;

/**
 * Opsi SPI mode faktor (ADR-037 butir 12, CR-062): {@code factor-mode} = {@code outbound} (kode dikirim ke pengguna,
 * ADR-032) atau {@code reverse} (pengguna mengirim pesan berisi token ke nomor bisnis). Tidak ada nilai = {@code outbound}
 * selama masa transisi, supaya login sekarang tidak berubah sampai konfigurasi lingkungan diganti. Nilai lain = tidak sah
 * (gagal-tertutup: tidak ada kode dan tidak ada tantangan).
 *
 * <p>{@code wa-business-number}: nomor bisnis WhatsApp Ruang Sehat untuk tautan {@code wa.me}, hanya digit format
 * internasional tanpa {@code +} (WhatsApp click to chat). Boleh kosong di {@code local}/{@code staging} (tombol diganti
 * panel simulator); wajib di production bila mode {@code reverse}.
 */
record ReverseSettings(Mode mode, String businessNumber) {
    static final String OPT_FACTOR_MODE = "factor-mode";
    static final String OPT_BUSINESS_NUMBER = "wa-business-number";
    /** Digit saja, 8 sampai 15 (panjang E.164 maksimum 15 digit termasuk kode negara). */
    static final Pattern BUSINESS_NUMBER = Pattern.compile("[1-9][0-9]{7,14}");

    enum Mode {
        OUTBOUND,
        REVERSE
    }

    sealed interface Parsed permits Ok, Invalid {}

    record Ok(ReverseSettings settings) implements Parsed {}

    record Invalid(String option) implements Parsed {}

    static Parsed parse(Function<String, String> option, DeployEnv env) {
        String m = option.apply(OPT_FACTOR_MODE);
        Mode mode;
        if (m == null || "outbound".equals(m)) {
            mode = Mode.OUTBOUND;
        } else if ("reverse".equals(m)) {
            mode = Mode.REVERSE;
        } else {
            return new Invalid(OPT_FACTOR_MODE);
        }
        String n = option.apply(OPT_BUSINESS_NUMBER);
        if (n != null && n.isEmpty()) {
            n = null;
        }
        if (n != null && !BUSINESS_NUMBER.matcher(n).matches()) {
            return new Invalid(OPT_BUSINESS_NUMBER);
        }
        if (mode == Mode.REVERSE && n == null && env == DeployEnv.PRODUCTION) {
            return new Invalid(OPT_BUSINESS_NUMBER);
        }
        return new Ok(new ReverseSettings(mode, n));
    }

    @Override
    public String toString() {
        return "ReverseSettings[mode=" + mode + ", businessNumber=" + (businessNumber == null ? "-" : "set") + "]";
    }
}
