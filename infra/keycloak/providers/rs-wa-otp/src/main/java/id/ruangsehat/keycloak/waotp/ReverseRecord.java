package id.ruangsehat.keycloak.waotp;

import java.util.Base64;
import java.util.HexFormat;
import java.util.regex.Pattern;

/**
 * Catatan tantangan reverse di catatan sesi autentikasi (ADR-037 butir 3a dan 4): ID tantangan, token, salt bukti,
 * rahasia pengikat sesi, ID kunci, waktu kedaluwarsa, tujuan, dan apakah sumber pesan masuk simulator. Hanya di memori
 * sesi autentikasi (pola {@link ChallengeRecord}); tidak pernah dicatat.
 *
 * <p>Bentuk teks {@code rv1;<id>;<token>;<salt>;<pengikat-hex>;<key_id>;<exp_ms>;<tujuan>;<sim|prov>}. Catatan rusak
 * dibaca sebagai "tidak ada tantangan".
 */
record ReverseRecord(String challengeId, String token, byte[] salt, byte[] binding, String keyId, long expiresAtMillis,
        Purpose purpose, boolean simulator) {
    static final int BINDING_LEN = 32;
    /** {@code RS-} + 10 simbol alfabet ADR-032 butir 5 (relay {@code reverse::ALPHABET}). */
    static final Pattern TOKEN = Pattern.compile("RS-[2-9A-HJKMNP-Z]{10}");
    private static final String VERSION = "rv1";

    ReverseRecord {
        salt = salt.clone();
        binding = binding.clone();
    }

    @Override
    public byte[] salt() {
        return salt.clone();
    }

    @Override
    public byte[] binding() {
        return binding.clone();
    }

    String bindingHex() {
        return HexFormat.of().formatHex(binding);
    }

    String encode() {
        return String.join(";", VERSION, challengeId, token, Base64.getEncoder().encodeToString(salt), bindingHex(), keyId,
                Long.toString(expiresAtMillis), purpose.wire(), simulator ? "sim" : "prov");
    }

    static ReverseRecord decode(String s) {
        if (s == null || s.length() > 400) {
            return null;
        }
        String[] p = s.split(";", -1);
        if (p.length != 9 || !VERSION.equals(p[0]) || !ChallengeRecord.UUID.matcher(p[1]).matches()
                || !TOKEN.matcher(p[2]).matches() || !WaOtpSettings.KEY_ID.matcher(p[5]).matches()
                || !("sim".equals(p[8]) || "prov".equals(p[8]))) {
            return null;
        }
        try {
            byte[] salt = Base64.getDecoder().decode(p[3]);
            byte[] binding = HexFormat.of().parseHex(p[4]);
            long exp = Long.parseLong(p[6]);
            Purpose purpose = Purpose.parse(p[7]);
            if (salt.length != ChallengeRecord.SALT_LEN || binding.length != BINDING_LEN || purpose == null) {
                return null;
            }
            return new ReverseRecord(p[1], p[2], salt, binding, p[5], exp, purpose, "sim".equals(p[8]));
        } catch (IllegalArgumentException e) {
            return null;
        }
    }

    /** Tanpa token, salt, dan pengikat. */
    @Override
    public String toString() {
        return "ReverseRecord[keyId=" + keyId + ", purpose=" + purpose + ", simulator=" + simulator + "]";
    }

    @Override
    public boolean equals(Object o) {
        return o instanceof ReverseRecord r && r.encode().equals(encode());
    }

    @Override
    public int hashCode() {
        return encode().hashCode();
    }
}
