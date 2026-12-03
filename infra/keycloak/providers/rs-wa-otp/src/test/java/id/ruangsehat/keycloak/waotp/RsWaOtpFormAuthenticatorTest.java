package id.ruangsehat.keycloak.waotp;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertSame;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.security.SecureRandom;
import java.util.List;
import java.util.Map;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.CsvSource;
import org.keycloak.authentication.AuthenticationFlowError;
import org.keycloak.models.AuthenticatorConfigModel;
import org.keycloak.models.utils.FormMessage;

/** Terjemahan rs-wa-otp-form ke API Keycloak (K1 review kode 96090bc), dengan konteks alur tiruan. */
class RsWaOtpFormAuthenticatorTest {
    private final KcHarness h = new KcHarness();
    private final Fixtures.FakeRelay relay = new Fixtures.FakeRelay();
    private final Fakes.Events events = new Fakes.Events();
    private final RsWaOtpFormAuthenticator auth =
            new RsWaOtpFormAuthenticator(new OtpEngine(Fixtures.parsed("local"), relay, new SecureRandom()), events);

    private void config(String purpose) {
        AuthenticatorConfigModel c = new AuthenticatorConfigModel();
        c.setConfig(Map.of(RsWaOtpFormAuthenticator.CONFIG_PURPOSE, purpose));
        h.config = c;
    }

    @Test
    void subjectUsesVerifiedPhoneRealmAndLoginPurposeByDefault() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        h.attrs.put(WaUser.ATTR_PHONE_PENDING, Fixtures.OTHER_PHONE);
        OtpEngine.Subject s = RsWaOtpFormAuthenticator.subject(h.ctx, h.userModel);
        assertEquals(new OtpEngine.Subject("korporat", Fixtures.ACCOUNT, Fixtures.PHONE, Purpose.LOGIN), s);
        config("reset");
        assertSame(Purpose.RESET, RsWaOtpFormAuthenticator.subject(h.ctx, h.userModel).purpose());
    }

    /** ADR-032 butir 7.3: pemulihan menunggu = tanpa penerima, juga bila gerbang terlewat (salah susun alur). */
    @Test
    void subjectHasNoRecipientWhileResetPending() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        h.attrs.put(WaUser.ATTR_RESET_PENDING, "1");
        OtpEngine.Subject s = RsWaOtpFormAuthenticator.subject(h.ctx, h.userModel);
        assertNull(s.recipient());
        assertFalse(s.valid());
    }

    @Test
    void resetPendingNeverCallsRelayAndRendersNotSent() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        h.attrs.put(WaUser.ATTR_RESET_PENDING, "1");
        auth.authenticate(h.ctx);
        assertTrue(relay.requests.isEmpty(), "relay tidak dipanggil");
        assertEquals(RsWaOtpFormAuthenticator.MSG_NOT_SENT, h.formRec.last("setError")[0]);
        assertEquals(List.of("rs_wa_otp_not_sent|rs_wa_reason=subject_invalid"), events.copies);
        assertEquals(1, h.count(h.ctxRec, "challenge"));
        h.params.add(RsWaOtpFormAuthenticator.PARAM_CODE, Fixtures.CODE);
        auth.action(h.ctx);
        assertFalse(h.ctxRec.called("success"));
        assertSame(AuthenticationFlowError.INVALID_CREDENTIALS, h.ctxRec.last("failureChallenge")[0]);
    }

    @Test
    void sentRendersHintAndValidityFromRelay() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        auth.authenticate(h.ctx);
        assertArrayEquals(new Object[] {RsWaOtpFormAuthenticator.MSG_SENT, new Object[] {"7890", "5"}},
                h.formRec.last("setInfo"));
        assertArrayEquals(new Object[] {"rsWaHint", "7890"}, h.formRec.last("setAttribute"));
        assertEquals(1, relay.requests.size());
    }

    @ParameterizedTest
    @CsvSource({"300,5", "240,4", "241,5", "61,2", "60,1", "1,1"})
    void validMinutesRoundsUp(long seconds, long minutes) {
        assertEquals(minutes, RsWaOtpFormAuthenticator.validMinutes(seconds));
    }

    @Test
    void wrongCodeUsesFailureChallengeAndCodeMessage() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        auth.authenticate(h.ctx);
        h.params.add(RsWaOtpFormAuthenticator.PARAM_CODE, "ZZZZZZ");
        auth.action(h.ctx);
        assertEquals(1, h.count(h.ctxRec, "failureChallenge"), "dihitung brute force (failureChallenge, bukan challenge)");
        assertSame(AuthenticationFlowError.INVALID_CREDENTIALS, h.ctxRec.last("failureChallenge")[0]);
        FormMessage m = (FormMessage) h.formRec.last("addError")[0];
        assertEquals(RsWaOtpFormAuthenticator.PARAM_CODE, m.getField());
        assertEquals(RsWaOtpFormAuthenticator.MSG_CODE_INVALID, m.getMessage());
        assertEquals(List.of("invalid_user_credentials|rs_wa_reason=wrong"), events.errors);
        assertFalse(h.ctxRec.called("success"));
    }

    @Test
    void correctCodeSucceedsWithOtpCategory() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        auth.authenticate(h.ctx);
        h.params.add(RsWaOtpFormAuthenticator.PARAM_CODE, Fixtures.CODE.toLowerCase(java.util.Locale.ROOT));
        auth.action(h.ctx);
        assertArrayEquals(new Object[] {"otp"}, h.ctxRec.last("success"));
        assertFalse(h.ctxRec.called("failureChallenge"));
        assertNull(h.notes.get(OtpEngine.NOTE_CHALLENGE), "sekali pakai");
    }

    @Test
    void reloadWithActiveChallengeDoesNotResend() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        auth.authenticate(h.ctx);
        auth.authenticate(h.ctx);
        assertEquals(1, relay.requests.size());
    }

    @Test
    void resendWithinCooldownSkipsRelay() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        auth.authenticate(h.ctx);
        h.params.add(RsWaOtpFormAuthenticator.PARAM_RESEND, "1");
        auth.action(h.ctx);
        assertEquals(1, relay.requests.size());
        assertEquals(RsWaOtpFormAuthenticator.MSG_WAIT, h.formRec.last("setInfo")[0]);
    }

    @Test
    void lockedAccountSendsAndChecksNothing() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        auth.authenticate(h.ctx);
        h.locked = true;
        h.params.add(RsWaOtpFormAuthenticator.PARAM_CODE, Fixtures.CODE);
        auth.action(h.ctx);
        assertFalse(h.ctxRec.called("success"), "kode benar pun tidak diterima saat terkunci");
        assertEquals(1, h.count(h.ctxRec, "forceChallenge"));
        assertEquals(RsWaOtpFormAuthenticator.MSG_UNIFORM, h.formRec.last("setError")[0]);
        assertNull(h.notes.get(OtpEngine.NOTE_CHALLENGE), "tantangan dibuang");
        assertEquals(List.of("user_temporarily_disabled"), events.errors);
        h.params.clear();
        h.params.add(RsWaOtpFormAuthenticator.PARAM_RESEND, "1");
        auth.action(h.ctx);
        assertEquals(1, relay.requests.size(), "tidak ada kirim saat terkunci");
    }

    @Test
    void configuredForReadsOnlyVerifiedPhone() {
        h.attrs.put(WaUser.ATTR_PHONE_PENDING, Fixtures.PHONE);
        assertFalse(auth.configuredFor(null, null, h.userModel));
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        assertTrue(auth.configuredFor(null, null, h.userModel));
    }
}
