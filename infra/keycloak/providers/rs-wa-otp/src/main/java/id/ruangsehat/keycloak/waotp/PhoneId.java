package id.ruangsehat.keycloak.waotp;

/** Normalisasi nomor kode masuk (ADR-032 butir 6, KEPUTUSAN-756); padanan crates/phone-id, vektor uji bersama. */
final class PhoneId {
    private static final int MAX_INPUT = 20;

    private PhoneId() {}

    /** Bentuk simpan +62..., atau null bila ditolak. Galat tidak membawa nilai masukan. */
    static String normalizeLogin(String input) {
        if (input == null || input.codePointCount(0, input.length()) > MAX_INPUT) {
            return null;
        }
        StringBuilder b = new StringBuilder(input.length());
        for (int i = 0; i < input.length(); i++) {
            char c = input.charAt(i);
            if (" -.()".indexOf(c) < 0) {
                b.append(c);
            }
        }
        String s = b.toString();
        if (s.startsWith("00")) {
            return null;
        }
        String rest;
        if (s.startsWith("+62")) {
            rest = s.substring(3);
        } else if (s.startsWith("62")) {
            rest = s.substring(2);
        } else if (s.startsWith("0")) {
            rest = s.substring(1);
        } else {
            return null;
        }
        String stored = "+62" + rest;
        return isStoredForm(stored) ? stored : null;
    }

    /** +62, lalu 8-13 digit ASCII yang tidak diawali 0. */
    static boolean isStoredForm(String s) {
        if (s == null || !s.startsWith("+62") || s.length() < 11 || s.length() > 16 || s.charAt(3) == '0') {
            return false;
        }
        for (int i = 3; i < s.length(); i++) {
            if (s.charAt(i) < '0' || s.charAt(i) > '9') {
                return false;
            }
        }
        return true;
    }

    /** Empat digit terakhir nomor bentuk simpan. */
    static String hint(String stored) {
        return stored.substring(stored.length() - 4);
    }
}
