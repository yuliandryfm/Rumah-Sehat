package id.ruangsehat.keycloak.waotp;

import java.io.ByteArrayOutputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.io.UncheckedIOException;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.MessageDigest;
import java.util.Locale;
import javax.crypto.Mac;
import javax.crypto.spec.SecretKeySpec;

/** MAC tantangan (KEPUTUSAN-755); padanan crates/otp-relay/src/mac.rs, vektor uji bersama. */
final class ChallengeMac {
    private static final String LABEL = "rs.otp-challenge.v1";

    private ChallengeMac() {}

    /** Bidang yang diikat MAC selain kode. */
    record Fields(byte[] salt, String challengeId, String realm, String accountRef, String purpose, String recipient) {
        /** Tanpa nomor, ID akun, dan salt (toString bawaan record memuat semua bidang). */
        @Override
        public String toString() {
            return "Fields[purpose=" + purpose + "]";
        }
    }

    static byte[] sign(byte[] key, Fields f, String code) {
        try {
            ByteArrayOutputStream buf = new ByteArrayOutputStream(256);
            DataOutputStream out = new DataOutputStream(buf);
            for (byte[] part : new byte[][] {
                utf8(LABEL), f.salt(), utf8(f.challengeId()), utf8(f.realm()), utf8(f.accountRef()),
                utf8(f.purpose()), utf8(f.recipient()), utf8(code)
            }) {
                out.writeInt(part.length); // u32 big-endian
                out.write(part);
            }
            Mac mac = Mac.getInstance("HmacSHA256");
            mac.init(new SecretKeySpec(key, "HmacSHA256"));
            return mac.doFinal(buf.toByteArray());
        } catch (IOException e) {
            throw new UncheckedIOException(e);
        } catch (GeneralSecurityException e) {
            // Penyebab disertakan (kunci tidak sah atau algoritme tidak tersedia); pesan JCA tidak memuat isi kunci.
            throw new IllegalStateException("HmacSHA256 gagal", e);
        }
    }

    static boolean matches(byte[] key, Fields f, String code, byte[] expected) {
        return MessageDigest.isEqual(sign(key, f, code), expected);
    }

    /** Ketikan HR menjadi ^[A-Z0-9]{6}$ (spasi dan tanda hubung dibuang, huruf besar), atau null. */
    static String normalizeCode(String input) {
        if (input == null || input.length() > 32) {
            return null;
        }
        // Hanya ASCII yang dibesarkan: toUpperCase memetakan huruf lain ke A-Z (misalnya eszett menjadi SS).
        if (!input.chars().allMatch(c -> c < 128)) {
            return null;
        }
        String s = input.replace(" ", "").replace("-", "").toUpperCase(Locale.ROOT);
        if (s.length() != 6) {
            return null;
        }
        for (int i = 0; i < 6; i++) {
            char c = s.charAt(i);
            if (!((c >= '0' && c <= '9') || (c >= 'A' && c <= 'Z'))) {
                return null;
            }
        }
        return s;
    }

    private static byte[] utf8(String s) {
        return s.getBytes(StandardCharsets.UTF_8);
    }
}
