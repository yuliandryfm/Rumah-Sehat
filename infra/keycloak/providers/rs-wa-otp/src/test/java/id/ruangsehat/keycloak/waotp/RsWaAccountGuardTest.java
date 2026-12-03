package id.ruangsehat.keycloak.waotp;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.time.Duration;
import java.time.Instant;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.CsvSource;
import org.keycloak.authentication.AuthenticationFlowError;
import org.keycloak.authentication.AuthenticatorFactory;
import org.keycloak.models.AuthenticationExecutionModel;
import org.keycloak.models.AuthenticatorConfigModel;
import org.keycloak.provider.ProviderConfigProperty;

/** rs-wa-account-guard (B7, KEPUTUSAN-837/838) dan aturan waktu pemulihan B1 (KEPUTUSAN-836). */
class RsWaAccountGuardTest {
    private static final Instant NOW = Instant.parse("2026-12-03T08:00:00Z");
    private static final Duration BLOCK = OtpPolicy.RECOVERY_RESET_BLOCK;

    @Test
    void recoveryResetBlockIsSevenDays() {
        assertEquals(Duration.ofDays(7), BLOCK);
    }

    @ParameterizedTest(name = "{0}")
    @CsvSource({
        // nama, mode, nomor terverifikasi, pemulihan menunggu, recovery_bound_at (NONE = tidak ada), hasil
        "sesi: nomor terverifikasi,session,true,false,NONE,ALLOW",
        "sesi: tanpa nomor,session,false,false,NONE,NOT_ENROLLED",
        "sesi: pemulihan menunggu,session,true,true,NONE,RESET_PENDING",
        "sesi: pemulihan baru tidak dipakai,session,true,false,2026-12-03T07:00:00Z,ALLOW",
        "reset: nomor terverifikasi tanpa pemulihan,reset,true,false,NONE,ALLOW",
        "reset: hanya nomor pending (K1),reset,false,false,NONE,NOT_ENROLLED",
        "reset: pemulihan menunggu,reset,true,true,NONE,RESET_PENDING",
        "reset: pemulihan 1 jam lalu,reset,true,false,2026-12-03T07:00:00Z,RECOVERY_RECENT",
        "reset: pemulihan 7 hari kurang 1 detik,reset,true,false,2026-11-26T08:00:01Z,RECOVERY_RECENT",
        "reset: pemulihan tepat 7 hari,reset,true,false,2026-11-26T08:00:00Z,ALLOW",
        "reset: pemulihan 8 hari lalu,reset,true,false,2026-11-25T08:00:00Z,ALLOW",
        "reset: waktu di masa depan,reset,true,false,2026-12-04T08:00:00Z,RECOVERY_RECENT",
        "reset: waktu rusak,reset,true,false,kemarin,RECOVERY_RECENT",
        "reset: waktu kosong,reset,true,false,'',RECOVERY_RECENT",
        "mode kosong,'',true,false,NONE,UNKNOWN_MODE",
        "mode huruf besar,SESSION,true,false,NONE,UNKNOWN_MODE",
        "mode tak dikenal,login,true,false,NONE,UNKNOWN_MODE",
    })
    void decisionTable(String name, String mode, boolean verified, boolean resetPending, String boundAt, String expected) {
        Map<String, String> a = attrs(verified, resetPending, "NONE".equals(boundAt) ? null : boundAt);
        assertEquals(WaUser.GuardDecision.valueOf(expected), WaUser.guard(mode, a::get, NOW), name);
    }

    @Test
    void nullModeIsUnknown() {
        Map<String, String> a = attrs(true, false, null);
        assertEquals(WaUser.GuardDecision.UNKNOWN_MODE, WaUser.guard(null, a::get, NOW));
    }

    @Test
    void boundaryFollowsTheConstant() {
        Map<String, String> a = attrs(true, false, NOW.minus(BLOCK).toString());
        assertEquals(WaUser.GuardDecision.ALLOW, WaUser.guard(WaUser.GUARD_RESET, a::get, NOW));
        assertEquals(WaUser.GuardDecision.RECOVERY_RECENT, WaUser.guard(WaUser.GUARD_RESET, a::get, NOW.minusMillis(1)));
    }

    @Test
    void allowsAndSucceeds() {
        KcHarness h = harness(WaUser.GUARD_SESSION);
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        Fakes.Events ev = new Fakes.Events();
        new RsWaAccountGuardAuthenticator(ev, NOW::toEpochMilli).authenticate(h.ctx);
        assertTrue(h.ctxRec.called("success"));
        assertFalse(h.ctxRec.called("failure"));
        assertEquals(List.of(), ev.errors);
    }

    @ParameterizedTest(name = "{0} {1}")
    @CsvSource({
        "session,NONE,rsWaGuardSesiDitolak,not_enrolled",
        "reset,NONE,rsWaGuardResetDitolak,not_enrolled",
        "reset,RESET,rsWaGuardResetDitolak,reset_pending",
        "reset,RECENT,rsWaGuardResetDitolak,recovery_recent",
        "session,RESET,rsWaGuardSesiDitolak,reset_pending",
        "lain,PHONE,rsWaGuardSesiDitolak,unknown_mode",
    })
    void deniesWithOnePagePerModeAndReasonOnlyInEvent(String mode, String state, String msg, String reason) {
        KcHarness h = harness(mode);
        switch (state) {
            case "RESET" -> {
                h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
                h.attrs.put(WaUser.ATTR_RESET_PENDING, "niat-1");
            }
            case "RECENT" -> {
                h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
                h.attrs.put(WaUser.ATTR_RECOVERY_BOUND_AT, NOW.minusSeconds(60).toString());
            }
            case "PHONE" -> h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
            default -> { }
        }
        Fakes.Events ev = new Fakes.Events();
        new RsWaAccountGuardAuthenticator(ev, NOW::toEpochMilli).authenticate(h.ctx);
        assertFalse(h.ctxRec.called("success"));
        Object[] f = h.ctxRec.last("failure");
        assertNotNull(f);
        assertEquals(AuthenticationFlowError.ACCESS_DENIED, f[0]);
        assertEquals(2, f.length, "penolakan membawa halaman, bukan galat tanpa respons");
        assertEquals(msg, h.formRec.last("setError")[0]);
        assertEquals(List.of("access_denied|rs_wa_guard=" + reason), ev.errors);
        assertFalse(ev.errors.get(0).contains(Fixtures.PHONE.substring(3)), "event tanpa nomor");
    }

    @Test
    void missingConfigDenies() {
        KcHarness h = new KcHarness();
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        h.config = null;
        Fakes.Events ev = new Fakes.Events();
        new RsWaAccountGuardAuthenticator(ev, NOW::toEpochMilli).authenticate(h.ctx);
        assertEquals(List.of("access_denied|rs_wa_guard=unknown_mode"), ev.errors);
        assertTrue(h.ctxRec.called("failure"));
    }

    @Test
    void postToDenialPageIsDeniedAgain() {
        KcHarness h = harness(WaUser.GUARD_SESSION);
        Fakes.Events ev = new Fakes.Events();
        new RsWaAccountGuardAuthenticator(ev, NOW::toEpochMilli).action(h.ctx);
        assertTrue(h.ctxRec.called("failure"));
        assertFalse(h.ctxRec.called("success"));
    }

    @Test
    void factoryIsRequiredOnlyWithoutUserSetupAndOutsideBruteForceCategories() {
        AuthenticatorFactory f = new RsWaAccountGuardAuthenticatorFactory();
        assertEquals("rs-wa-account-guard", f.getId());
        assertArrayEquals(new AuthenticationExecutionModel.Requirement[] {AuthenticationExecutionModel.Requirement.REQUIRED},
                f.getRequirementChoices());
        assertFalse(f.isUserSetupAllowed());
        assertTrue(f.isConfigurable());
        // DefaultBruteForceProtector.ALLOWED_AUTHENTICATION_CATEGORIES 26.8.2 (keycloak-services tidak di classpath).
        assertNotNull(f.getReferenceCategory());
        assertFalse(Set.of("password", "otp", "recovery-authn-code").contains(f.getReferenceCategory()));
        List<ProviderConfigProperty> props = f.getConfigProperties();
        assertEquals(1, props.size());
        assertEquals(RsWaAccountGuardAuthenticator.CONFIG_MODE, props.get(0).getName());
        assertEquals(List.of("session", "reset"), props.get(0).getOptions());
        RsWaAccountGuardAuthenticator a = assertInstanceOf(RsWaAccountGuardAuthenticator.class, f.create(null));
        assertTrue(a.requiresUser());
        assertTrue(a.configuredFor(null, null, null));
    }

    @Test
    void modeReadsOnlyTheGuardKey() {
        assertNull(RsWaAccountGuardAuthenticator.mode(null));
        AuthenticatorConfigModel c = new AuthenticatorConfigModel();
        c.setConfig(new HashMap<>(Map.of("rs-wa-purpose", "reset")));
        assertNull(RsWaAccountGuardAuthenticator.mode(c));
    }

    private static KcHarness harness(String mode) {
        KcHarness h = new KcHarness();
        AuthenticatorConfigModel c = new AuthenticatorConfigModel();
        c.setConfig(new HashMap<>(Map.of(RsWaAccountGuardAuthenticator.CONFIG_MODE, mode)));
        h.config = c;
        return h;
    }

    private static Map<String, String> attrs(boolean verified, boolean resetPending, String boundAt) {
        Map<String, String> a = new HashMap<>();
        if (verified) {
            a.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        } else {
            a.put(WaUser.ATTR_PHONE_PENDING, Fixtures.PHONE);
        }
        if (resetPending) {
            a.put(WaUser.ATTR_RESET_PENDING, "niat-1");
        }
        if (boundAt != null) {
            a.put(WaUser.ATTR_RECOVERY_BOUND_AT, boundAt);
        }
        return a;
    }
}
