package id.ruangsehat.keycloak.waotp;

import java.security.SecureRandom;
import java.util.ArrayList;
import java.util.Base64;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import java.util.function.Function;

/** Data sintetis untuk test (nomor 0812-3456-7890 fiktif, kunci dan token acak per test). */
final class Fixtures {
    static final String PHONE = "+6281234567890";
    static final String OTHER_PHONE = "+6281298765432";
    static final String ACCOUNT = "0193b7a2-5c1e-7d4f-8a90-1b2c3d4e5f60";
    static final String CODE = "K7P2QX";
    static final String TOKEN = "uji-token-" + "x".repeat(40);
    static final byte[] KEY = bytes(32, 1);
    static final byte[] PREV_KEY = bytes(32, 2);
    static final String KEY_B64 = Base64.getEncoder().encodeToString(KEY);
    static final String PREV_KEY_B64 = Base64.getEncoder().encodeToString(PREV_KEY);
    static final String SESSION = "root-session-uji";
    static final String TAB = "tab-uji";
    static final long T0 = 1_796_000_000_000L;

    private Fixtures() {}

    static byte[] bytes(int n, int seed) {
        byte[] b = new byte[n];
        for (int i = 0; i < n; i++) {
            b[i] = (byte) (seed * 31 + i);
        }
        return b;
    }

    static Map<String, String> options(String deployEnv) {
        Map<String, String> m = new HashMap<>();
        if (deployEnv != null) {
            m.put("deploy-env", deployEnv);
        }
        m.put("relay-url", "https://otp-relay:8443/otp/v1/challenges");
        m.put("relay-ca-file", "/opt/keycloak/conf/truststores/rs-otp-relay-ca.pem");
        m.put("relay-token", TOKEN);
        m.put("mac-key-id", "k1");
        m.put("mac-key", KEY_B64);
        return m;
    }

    static WaOtpSettings.Parsed parsed(String deployEnv) {
        return WaOtpSettings.parse(options(deployEnv)::get);
    }

    static OtpEngine.Subject subject() {
        return new OtpEngine.Subject("korporat", ACCOUNT, PHONE, Purpose.LOGIN);
    }

    /** Catatan sesi dalam memori. */
    static final class MapNotes implements OtpEngine.Notes {
        final Map<String, String> m = new HashMap<>();

        @Override
        public String get(String key) {
            return m.get(key);
        }

        @Override
        public void set(String key, String value) {
            m.put(key, value);
        }

        @Override
        public void remove(String key) {
            m.remove(key);
        }
    }

    /** Relay tiruan: menerbitkan MAC untuk {@link #CODE} dengan kunci {@code key}, atau jawaban lain. */
    static final class FakeRelay implements RelayClient {
        final List<String> keys = new ArrayList<>();
        final List<Request> requests = new ArrayList<>();
        Function<Request, Response> answer;
        String keyId = "k1";
        byte[] key = KEY;
        String code = CODE;
        String mode = "static";
        long expiresInS = 300;
        String hint = null;

        FakeRelay() {
            answer = this::issue;
        }

        Response issue(Request r) {
            byte[] salt = new byte[16];
            new SecureRandom().nextBytes(salt);
            String id = UUID.randomUUID().toString();
            byte[] mac = ChallengeMac.sign(key, new ChallengeMac.Fields(salt, id, "korporat", r.accountRef(),
                    r.purpose().wire(), r.recipient()), code);
            return new Issued(id, salt, mac, keyId, expiresInS, mode, hint != null ? hint : PhoneId.hint(r.recipient()));
        }

        @Override
        public Response create(String idempotencyKey, Request request) {
            keys.add(idempotencyKey);
            requests.add(request);
            return answer.apply(request);
        }
    }
}
