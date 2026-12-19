package id.ruangsehat.keycloak.waotp;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertSame;
import static org.junit.jupiter.api.Assertions.assertTrue;

import id.ruangsehat.keycloak.waotp.ReverseEngineTest.FakeReverseRelay;
import java.security.SecureRandom;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import org.junit.jupiter.api.Test;
import org.keycloak.authentication.AuthenticationFlowError;

/** rs-wa-otp-form mode reverse lewat API Keycloak tiruan (ADR-037, CR-062). */
class ReverseFormTest {
    private final KcHarness h = new KcHarness();
    private final Fakes.Events events = new Fakes.Events();

    private RsWaOtpFormAuthenticator auth(FakeReverseRelay relay, String env, String mode) {
        Map<String, String> m = new HashMap<>();
        if (mode != null) {
            m.put("factor-mode", mode);
        }
        m.put("wa-business-number", "6281100000000");
        OtpEngine otp = new OtpEngine(Fixtures.parsed(env), relay, new SecureRandom());
        ReverseEngine rv = new ReverseEngine(Fixtures.parsed(env), ReverseSettings.parse(m::get, DeployEnv.parse(env)),
                relay, new SecureRandom());
        return new RsWaOtpFormAuthenticator(otp, rv, events);
    }

    /** Semua atribut formulir yang diberikan ke templat, nama ke nilai. */
    private Map<String, Object> attributes() {
        Map<String, Object> out = new HashMap<>();
        for (int i = 0; i < h.formRec.calls.size(); i++) {
            if ("setAttribute".equals(h.formRec.calls.get(i))) {
                Object[] a = h.formRec.args.get(i);
                out.put((String) a[0], a[1]);
            }
        }
        return out;
    }

    @Test
    void reverseModeRendersLinkWithoutExposingTokenAsAttribute() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        FakeReverseRelay relay = new FakeReverseRelay("provider");
        auth(relay, "production", "reverse").authenticate(h.ctx);
        assertEquals(ReverseForm.TEMPLATE, h.formRec.last("createForm")[0]);
        Map<String, Object> a = attributes();
        assertEquals("7890", a.get("rsWaHint"));
        assertEquals(Boolean.TRUE, a.get("rsWaRvAktif"));
        assertEquals(Boolean.FALSE, a.get("rsWaRvSimulator"));
        String link = (String) a.get("rsWaRvTautan");
        assertTrue(link.startsWith("https://wa.me/6281100000000?text=") && link.contains(ReverseEngineTest.RV_TOKEN));
        // Token hanya di tautan: tidak ada atribut lain yang memuatnya, dan nomor lengkap tidak pernah ke templat.
        for (Map.Entry<String, Object> e : a.entrySet()) {
            if (!e.getKey().equals("rsWaRvTautan")) {
                assertFalse(String.valueOf(e.getValue()).contains("RS-"), e.getKey());
            }
            assertFalse(String.valueOf(e.getValue()).contains("81234567890"), e.getKey());
        }
        // Muat ulang tidak membuat tantangan baru.
        auth(relay, "production", "reverse").authenticate(h.ctx);
        assertEquals(1, relay.created.size());
    }

    @Test
    void outboundIsDefaultAndUnchanged() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        FakeReverseRelay relay = new FakeReverseRelay("provider");
        auth(relay, "local", null).authenticate(h.ctx);
        assertEquals(RsWaOtpFormAuthenticator.TEMPLATE, h.formRec.last("createForm")[0]);
        assertTrue(relay.created.isEmpty());
    }

    @Test
    void verifiedSucceeds() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        FakeReverseRelay relay = new FakeReverseRelay("simulator");
        RsWaOtpFormAuthenticator a = auth(relay, "local", "reverse");
        a.authenticate(h.ctx);
        assertEquals(Boolean.TRUE, attributes().get("rsWaRvSimulator"));
        h.params.add(ReverseForm.PARAM_SIMULATE, "1");
        h.params.add(ReverseForm.PARAM_SIM_SENDER, "081234567890");
        relay.status = new RelayClient.Verified(proofFor(), "k1");
        a.action(h.ctx);
        assertEquals(1, relay.simulated.size());
        assertTrue(h.ctxRec.called("success"));
    }

    @Test
    void mismatchCountsAsFailureWithUniformMessage() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        FakeReverseRelay relay = new FakeReverseRelay("provider");
        RsWaOtpFormAuthenticator a = auth(relay, "production", "reverse");
        a.authenticate(h.ctx);
        relay.status = new RelayClient.Closed("mismatch");
        h.params.add("login", "1");
        a.action(h.ctx);
        assertFalse(h.ctxRec.called("success"));
        assertSame(AuthenticationFlowError.INVALID_CREDENTIALS, h.ctxRec.last("failureChallenge")[0]);
        assertEquals(ReverseForm.MSG_INVALID, h.formRec.last("setError")[0]);
        assertEquals(List.of("invalid_user_credentials|rs_wa_reason=reverse_mismatch"), events.errors);
    }

    @Test
    void expiredIsNotAFailureButSameMessage() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        FakeReverseRelay relay = new FakeReverseRelay("provider");
        RsWaOtpFormAuthenticator a = auth(relay, "production", "reverse");
        a.authenticate(h.ctx);
        relay.status = new RelayClient.Closed("expired");
        a.action(h.ctx);
        assertFalse(h.ctxRec.called("failureChallenge"));
        assertEquals(ReverseForm.MSG_INVALID, h.formRec.last("setError")[0]);
    }

    @Test
    void simulateIgnoredInProductionEvenIfPosted() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        FakeReverseRelay relay = new FakeReverseRelay("provider");
        RsWaOtpFormAuthenticator a = auth(relay, "production", "reverse");
        a.authenticate(h.ctx);
        h.params.add(ReverseForm.PARAM_SIMULATE, "1");
        h.params.add(ReverseForm.PARAM_SIM_SENDER, Fixtures.PHONE);
        a.action(h.ctx);
        assertTrue(relay.simulated.isEmpty());
        assertFalse(h.ctxRec.called("success"));
    }

    private static byte[] proofFor() {
        ChallengeMac.Fields f = new ChallengeMac.Fields(ReverseEngineTest.SALT, ReverseEngineTest.CHALLENGE, "korporat",
                Fixtures.ACCOUNT, "login", Fixtures.PHONE);
        return ChallengeMac.sign(Fixtures.KEY, f, ReverseEngine.PROOF_PREFIX + ReverseEngineTest.RV_TOKEN);
    }
}
