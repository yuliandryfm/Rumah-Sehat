package id.ruangsehat.keycloak.waotp;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNull;

import java.util.HashMap;
import java.util.Map;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.CsvSource;

class SettingsAndGateTest {
    @Test
    void validOptionsParse() {
        WaOtpSettings s = assertInstanceOf(WaOtpSettings.Ok.class, Fixtures.parsed("staging")).settings();
        assertEquals(DeployEnv.STAGING, s.deployEnv());
        assertEquals("otp-relay", s.relayUri().getHost());
        assertEquals(1, s.macKeys().size());
        String text = s.toString();
        assertFalse(text.contains(Fixtures.TOKEN));
        assertFalse(text.contains(Fixtures.KEY_B64));
    }

    @ParameterizedTest
    @CsvSource(nullValues = "NULL", value = {
        "relay-url,NULL", "relay-url,http://otp-relay:8443/otp/v1/challenges", "relay-url,https://u:p@otp-relay/otp",
        "relay-url,https://otp-relay/otp?x=1", "relay-url,https://otp-relay", "relay-url,bukan url",
        "relay-ca-file,NULL", "relay-ca-file,' '",
        "relay-token,NULL", "relay-token,pendek", "relay-token,'token dengan spasi yang cukup panjang sekali ya'",
        "mac-key-id,NULL", "mac-key-id,K1", "mac-key-id,kunci_1", "mac-key-id,123456789012345678901234567890123",
        "mac-key,NULL", "mac-key,AAAA", "mac-key,bukan-base64!!",
        "mac-key-previous-id,k1", "mac-key-previous-id,K0", "mac-key-previous,AAAA",
    })
    void invalidOptionNamedWithoutValue(String option, String value) {
        Map<String, String> o = new HashMap<>(Fixtures.options("local"));
        if (option.startsWith("mac-key-previous")) {
            o.put("mac-key-previous-id", "k0");
            o.put("mac-key-previous", Fixtures.PREV_KEY_B64);
        }
        if (value == null) {
            o.remove(option);
        } else {
            o.put(option, value);
        }
        WaOtpSettings.Invalid inv = assertInstanceOf(WaOtpSettings.Invalid.class, WaOtpSettings.parse(o::get));
        assertEquals(option, inv.option());
        assertEquals(DeployEnv.LOCAL, inv.deployEnv());
    }

    @Test
    void previousKeyNeedsBothParts() {
        Map<String, String> o = new HashMap<>(Fixtures.options("local"));
        o.put("mac-key-previous", Fixtures.PREV_KEY_B64);
        assertEquals("mac-key-previous-id",
                assertInstanceOf(WaOtpSettings.Invalid.class, WaOtpSettings.parse(o::get)).option());
        o.remove("mac-key-previous");
        o.put("mac-key-previous-id", "k0");
        assertEquals("mac-key-previous",
                assertInstanceOf(WaOtpSettings.Invalid.class, WaOtpSettings.parse(o::get)).option());
    }

    @Test
    void missingCaFileFailsClosedAtStartup() {
        Map<String, String> o = new HashMap<>(Fixtures.options("local"));
        o.put("relay-ca-file", "/tidak/ada/ca.pem");
        OtpEngine e = RsWaOtpFormAuthenticatorFactory.engine(o::get, new java.security.SecureRandom());
        OtpEngine.NotSent n = assertInstanceOf(OtpEngine.NotSent.class,
                e.send(Fixtures.subject(), new Fixtures.MapNotes(), Fixtures.SESSION, Fixtures.TAB, Fixtures.T0));
        assertEquals(OtpEngine.Unavailable.CONFIG_INVALID, n.reason());
    }

    @Test
    void noOptionsAtAllFailsClosed() {
        OtpEngine e = RsWaOtpFormAuthenticatorFactory.engine(k -> null, new java.security.SecureRandom());
        assertEquals(OtpEngine.Unavailable.CONFIG_INVALID, assertInstanceOf(OtpEngine.NotSent.class,
                e.send(Fixtures.subject(), new Fixtures.MapNotes(), Fixtures.SESSION, Fixtures.TAB, Fixtures.T0)).reason());
    }

    @ParameterizedTest
    @CsvSource(nullValues = "NULL", value = {
        // rs_wa_phone, rs_wa_phone_pending, rs_wa_reset_pending, keputusan
        "+6281234567890,NULL,NULL,ALLOW",
        "NULL,NULL,NULL,NOT_ENROLLED",
        "NULL,+6281234567890,NULL,NOT_ENROLLED",
        "081234567890,NULL,NULL,NOT_ENROLLED",
        "+62 812-3456-7890,NULL,NULL,NOT_ENROLLED",
        "'',NULL,NULL,NOT_ENROLLED",
        "+6281234567890,NULL,1,RESET_PENDING",
        "+6281234567890,NULL,'',RESET_PENDING",
        "NULL,NULL,1,RESET_PENDING",
    })
    void gateDecision(String phone, String pending, String reset, WaUser.GateDecision want) {
        Map<String, String> attrs = new HashMap<>();
        attrs.put(WaUser.ATTR_PHONE, phone);
        attrs.put(WaUser.ATTR_PHONE_PENDING, pending);
        attrs.put(WaUser.ATTR_RESET_PENDING, reset);
        assertEquals(want, WaUser.gate(attrs::get));
        if (want != WaUser.GateDecision.ALLOW && !"+6281234567890".equals(phone)) {
            assertNull(WaUser.verifiedPhone(attrs::get), "nomor pending tidak pernah menjadi faktor");
        }
    }

    /** K1 review kode 96090bc: penerima kode masuk = nomor terverifikasi, kecuali pemulihan menunggu. */
    @ParameterizedTest
    @CsvSource(nullValues = "NULL", value = {
        // rs_wa_phone, rs_wa_phone_pending, rs_wa_reset_pending, penerima
        "+6281234567890,NULL,NULL,+6281234567890",
        "+6281234567890,+6281298765432,NULL,+6281234567890",
        "+6281234567890,NULL,1,NULL",
        "+6281234567890,NULL,'',NULL",
        "NULL,+6281298765432,NULL,NULL",
        "081234567890,NULL,NULL,NULL",
    })
    void recipientOnlyVerifiedPhoneWithoutPendingReset(String phone, String pending, String reset, String want) {
        Map<String, String> attrs = new HashMap<>();
        attrs.put(WaUser.ATTR_PHONE, phone);
        attrs.put(WaUser.ATTR_PHONE_PENDING, pending);
        attrs.put(WaUser.ATTR_RESET_PENDING, reset);
        assertEquals(want, WaUser.recipient(attrs::get));
    }

    @Test
    void challengeMacFieldsToStringHasNoPhoneOrAccount() {
        String t = new ChallengeMac.Fields(new byte[16], "id", "korporat", Fixtures.ACCOUNT, "login", Fixtures.PHONE).toString();
        assertFalse(t.contains(Fixtures.PHONE) || t.contains("81234567890") || t.contains(Fixtures.ACCOUNT), t);
    }

    @Test
    void factoriesDeclareContract() {
        RsWaOtpFormAuthenticatorFactory f = new RsWaOtpFormAuthenticatorFactory();
        assertEquals("rs-wa-otp-form", f.getId());
        assertEquals("otp", f.getReferenceCategory());
        assertFalse(f.isUserSetupAllowed());
        RsWaGateAuthenticatorFactory g = new RsWaGateAuthenticatorFactory();
        assertEquals("rs-wa-gate", g.getId());
        assertFalse(g.isUserSetupAllowed());
        // Kategori brute force sama dengan formulir password bawaan (UsernamePasswordFormFactory).
        assertEquals("password", g.getReferenceCategory());
        assertEquals(java.util.List.of(org.keycloak.models.AuthenticationExecutionModel.Requirement.REQUIRED),
                java.util.List.of(g.getRequirementChoices()));
        org.junit.jupiter.api.Assertions.assertTrue(new RsWaGateAuthenticator(null).configuredFor(null, null, null));
        assertFalse(new RsWaGateAuthenticator(null).requiresUser());
        for (var p : f.getConfigMetadata()) {
            boolean secret = p.getName().equals("relay-token") || p.getName().startsWith("mac-key") && !p.getName().endsWith("id");
            assertEquals(secret, p.isSecret(), p.getName());
        }
    }
}
