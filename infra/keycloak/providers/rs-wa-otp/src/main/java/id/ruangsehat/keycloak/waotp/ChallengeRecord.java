package id.ruangsehat.keycloak.waotp;

import java.util.Base64;
import java.util.regex.Pattern;

/**
 * Catatan tantangan aktif di catatan sesi autentikasi Keycloak (ADR-032 butir 3): ID tantangan, salt, MAC, ID kunci,
 * waktu kedaluwarsa, penghitung salah, dan tujuan. Tidak memuat kode maupun nomor. Catatan sesi autentikasi hidup di
 * cache Keycloak, bukan basis data (diuji {@code keycloak-check}).
 *
 * <p>Bentuk teks {@code v1;<id>;<salt>;<mac>;<key_id>;<exp_ms>;<salah>;<tujuan>}. Setiap bagian divalidasi saat dibaca;
 * catatan rusak dibaca sebagai "tidak ada tantangan" (gagal-tertutup).
 */
record ChallengeRecord(String challengeId, byte[] salt, byte[] mac, String keyId, long expiresAtMillis, int failures,
        Purpose purpose) {
    static final int SALT_LEN = 16;
    static final int MAC_LEN = 32;
    /** UUID kanonik huruf kecil, bentuk {@code challenge_id} relay. */
    static final Pattern UUID = Pattern.compile("[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}");
    private static final String VERSION = "v1";

    ChallengeRecord {
        salt = salt.clone();
        mac = mac.clone();
    }

    @Override
    public byte[] salt() {
        return salt.clone();
    }

    @Override
    public byte[] mac() {
        return mac.clone();
    }

    ChallengeRecord withFailures(int n) {
        return new ChallengeRecord(challengeId, salt, mac, keyId, expiresAtMillis, n, purpose);
    }

    String encode() {
        Base64.Encoder b = Base64.getEncoder();
        return String.join(";", VERSION, challengeId, b.encodeToString(salt), b.encodeToString(mac), keyId,
                Long.toString(expiresAtMillis), Integer.toString(failures), purpose.wire());
    }

    /** Catatan dari teks, atau null bila tidak ada atau rusak. */
    static ChallengeRecord decode(String s) {
        if (s == null || s.length() > 256) {
            return null;
        }
        String[] p = s.split(";", -1);
        if (p.length != 8 || !VERSION.equals(p[0]) || !UUID.matcher(p[1]).matches()
                || !WaOtpSettings.KEY_ID.matcher(p[4]).matches()) {
            return null;
        }
        try {
            byte[] salt = Base64.getDecoder().decode(p[2]);
            byte[] mac = Base64.getDecoder().decode(p[3]);
            long exp = Long.parseLong(p[5]);
            int failures = Integer.parseInt(p[6]);
            Purpose purpose = Purpose.parse(p[7]);
            if (salt.length != SALT_LEN || mac.length != MAC_LEN || failures < 0 || purpose == null) {
                return null;
            }
            return new ChallengeRecord(p[1], salt, mac, p[4], exp, failures, purpose);
        } catch (IllegalArgumentException e) {
            return null;
        }
    }

    /** Tanpa salt dan MAC (MAC setara kode bagi pemegang K_host). */
    @Override
    public String toString() {
        return "ChallengeRecord[keyId=" + keyId + ", failures=" + failures + ", purpose=" + purpose + "]";
    }

    @Override
    public boolean equals(Object o) {
        return o instanceof ChallengeRecord r && r.encode().equals(encode());
    }

    @Override
    public int hashCode() {
        return encode().hashCode();
    }
}
