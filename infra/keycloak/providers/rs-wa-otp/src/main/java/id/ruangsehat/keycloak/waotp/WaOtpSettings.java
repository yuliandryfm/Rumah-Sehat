package id.ruangsehat.keycloak.waotp;

import java.net.URI;
import java.net.URISyntaxException;
import java.nio.file.Path;
import java.util.Base64;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.function.Function;
import java.util.regex.Pattern;

/**
 * Konfigurasi autentikator dari opsi SPI provider {@code rs-wa-otp-form} (KEPUTUSAN-793). Opsi diberikan saat start
 * Keycloak, misalnya {@code KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__RELAY_URL}; nilai rahasia tidak pernah ada di image,
 * berkas yang di-commit, atau log. Penyerahan nilai di staging dan production milik A32-T9.
 *
 * <p>Galat hanya menyebut nama opsi, tidak pernah nilainya. {@code deploy-env} tidak pernah galat: nilai yang tidak
 * dikenal dibaca production (gagal-tertutup).
 */
record WaOtpSettings(DeployEnv deployEnv, URI relayUri, Path relayCaFile, String relayToken, Map<String, byte[]> macKeys) {
    static final String OPT_DEPLOY_ENV = "deploy-env";
    static final String OPT_RELAY_URL = "relay-url";
    static final String OPT_RELAY_CA_FILE = "relay-ca-file";
    static final String OPT_RELAY_TOKEN = "relay-token";
    static final String OPT_MAC_KEY_ID = "mac-key-id";
    static final String OPT_MAC_KEY = "mac-key";
    static final String OPT_MAC_KEY_PREVIOUS_ID = "mac-key-previous-id";
    static final String OPT_MAC_KEY_PREVIOUS = "mac-key-previous";

    /** Panjang token pembawa minimum, sama dengan relay ({@code otp_relay::MIN_BEARER_LEN}). */
    static final int MIN_TOKEN_LEN = 32;
    static final int MAX_TOKEN_LEN = 512;
    /** {@code K_host} 256 bit (ADR-032 butir 3). */
    static final int MAC_KEY_LEN = 32;
    static final Pattern KEY_ID = Pattern.compile("[a-z0-9-]{1,32}");

    WaOtpSettings {
        macKeys = Collections.unmodifiableMap(new LinkedHashMap<>(macKeys));
    }

    /** Hasil membaca opsi: {@link Ok} atau {@link Invalid} (nama opsi saja). */
    sealed interface Parsed permits Ok, Invalid {}

    record Ok(WaOtpSettings settings) implements Parsed {}

    record Invalid(DeployEnv deployEnv, String option) implements Parsed {}

    static Parsed parse(Function<String, String> option) {
        DeployEnv env = DeployEnv.parse(option.apply(OPT_DEPLOY_ENV));
        URI uri = relayUri(option.apply(OPT_RELAY_URL));
        if (uri == null) {
            return new Invalid(env, OPT_RELAY_URL);
        }
        String ca = option.apply(OPT_RELAY_CA_FILE);
        if (ca == null || ca.isBlank()) {
            return new Invalid(env, OPT_RELAY_CA_FILE);
        }
        String token = option.apply(OPT_RELAY_TOKEN);
        if (!validToken(token)) {
            return new Invalid(env, OPT_RELAY_TOKEN);
        }
        Map<String, byte[]> keys = new LinkedHashMap<>();
        String id = option.apply(OPT_MAC_KEY_ID);
        if (id == null || !KEY_ID.matcher(id).matches()) {
            return new Invalid(env, OPT_MAC_KEY_ID);
        }
        byte[] key = macKey(option.apply(OPT_MAC_KEY));
        if (key == null) {
            return new Invalid(env, OPT_MAC_KEY);
        }
        keys.put(id, key);
        // Kunci sebelumnya hanya selama rotasi (dua kunci diterima paling lama 10 menit, ADR-032 butir 3): keduanya
        // diisi atau keduanya kosong, dan ID-nya berbeda dari kunci aktif.
        String prevId = option.apply(OPT_MAC_KEY_PREVIOUS_ID);
        String prevKey = option.apply(OPT_MAC_KEY_PREVIOUS);
        if (prevId != null || prevKey != null) {
            if (prevId == null || !KEY_ID.matcher(prevId).matches() || prevId.equals(id)) {
                return new Invalid(env, OPT_MAC_KEY_PREVIOUS_ID);
            }
            byte[] prev = macKey(prevKey);
            if (prev == null) {
                return new Invalid(env, OPT_MAC_KEY_PREVIOUS);
            }
            keys.put(prevId, prev);
        }
        return new Ok(new WaOtpSettings(env, uri, Path.of(ca), token, keys));
    }

    /** Hanya {@code https://host[:port]/path}, tanpa info pengguna, kueri, atau fragmen. */
    private static URI relayUri(String value) {
        if (value == null) {
            return null;
        }
        try {
            URI u = new URI(value);
            if (!"https".equals(u.getScheme()) || u.getHost() == null || u.getRawUserInfo() != null
                    || u.getRawQuery() != null || u.getRawFragment() != null || u.getRawPath() == null
                    || u.getRawPath().isEmpty()) {
                return null;
            }
            return u;
        } catch (URISyntaxException e) {
            return null;
        }
    }

    /** ASCII tampak saja (aman sebagai nilai header), panjang {@value #MIN_TOKEN_LEN}..{@value #MAX_TOKEN_LEN}. */
    private static boolean validToken(String t) {
        if (t == null || t.length() < MIN_TOKEN_LEN || t.length() > MAX_TOKEN_LEN) {
            return false;
        }
        return t.chars().allMatch(c -> c >= 0x21 && c <= 0x7e);
    }

    /** Base64 standar tepat 32 byte, bentuk sama dengan relay ({@code MacKey::new}). */
    private static byte[] macKey(String b64) {
        if (b64 == null) {
            return null;
        }
        try {
            byte[] raw = Base64.getDecoder().decode(b64);
            return raw.length == MAC_KEY_LEN ? raw : null;
        } catch (IllegalArgumentException e) {
            return null;
        }
    }

    /** Tanpa nilai rahasia: hanya lingkungan, alamat relay, dan ID kunci. */
    @Override
    public String toString() {
        return "WaOtpSettings[deployEnv=" + deployEnv + ", relayUri=" + relayUri + ", keys=" + macKeys.keySet() + "]";
    }
}
