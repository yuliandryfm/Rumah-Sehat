package id.ruangsehat.keycloak.waotp;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertSame;
import static org.junit.jupiter.api.Assertions.assertTrue;

import id.ruangsehat.keycloak.waotp.Fakes.Rec;
import java.util.List;
import java.util.function.Consumer;
import org.junit.jupiter.api.Test;
import org.keycloak.authentication.AuthenticationFlowContext;
import org.keycloak.authentication.AuthenticationFlowError;
import org.keycloak.authentication.Authenticator;
import org.keycloak.forms.login.LoginFormsProvider;
import org.keycloak.models.utils.FormMessage;

/**
 * Gerbang rs-wa-gate (KEPUTUSAN-762, KEPUTUSAN-796) dengan autentikator password tiruan: sukses ditahan sampai gerbang
 * memutuskan; penolakan meniru badPasswordHandler Keycloak 26.8.2. Perilaku DOM nyata diuji keycloak-check ephemeral.
 */
class RsWaGateAuthenticatorTest {
    private final KcHarness h = new KcHarness();
    private final Fakes.Events events = new Fakes.Events();
    private final Rec passwordRec = new Rec();
    private final RsWaGateAuthenticator gate =
            new RsWaGateAuthenticator(Fakes.fake(Authenticator.class, passwordRec), events);

    /** Autentikator password bawaan: perilaku di authenticate dan action. */
    private void password(Consumer<AuthenticationFlowContext> behaviour) {
        passwordRec.on("action", a -> {
            behaviour.accept((AuthenticationFlowContext) a[0]);
            return null;
        });
        passwordRec.on("authenticate", a -> {
            behaviour.accept((AuthenticationFlowContext) a[0]);
            return null;
        });
    }

    /** Password benar seperti validateUserAndPassword: catatan, rememberMe dari POST, pengguna ditetapkan, sukses. */
    private void correctPassword(boolean rememberMe) {
        password(c -> {
            c.getAuthenticationSession().setAuthNote(RsWaGateAuthenticator.NOTE_PASSWORD_VALIDATED, "true");
            if (rememberMe) {
                c.getAuthenticationSession().setAuthNote(RsWaGateAuthenticator.NOTE_REMEMBER_ME, "true");
            } else {
                c.getAuthenticationSession().removeAuthNote(RsWaGateAuthenticator.NOTE_REMEMBER_ME);
            }
            c.setUser(h.userModel);
            c.success("password");
        });
    }

    private void assertRejectedLikeBadPassword(String reason) {
        assertFalse(h.ctxRec.called("success"), "sukses tidak diteruskan ke Keycloak");
        assertEquals(1, h.count(h.ctxRec, "failureChallenge"));
        assertSame(AuthenticationFlowError.INVALID_CREDENTIALS, h.ctxRec.last("failureChallenge")[0]);
        assertEquals(List.of("invalid_user_credentials|rs_wa_gate=" + reason), events.errors);
        assertSame(h.userModel, events.users.get(0));
        assertArrayEquals(new Object[] {KcHarness.EXECUTION_ID}, h.formRec.last("setExecution"));
        FormMessage m = (FormMessage) h.formRec.last("addError")[0];
        assertEquals("password", m.getField());
        assertEquals("invalidUserMessage", m.getMessage());
        assertEquals(1, h.count(h.formRec, "createLoginUsernamePassword"));
        assertFalse(h.formRec.called("setError") || h.formRec.called("setInfo"), "satu galat isian, seperti password salah");
    }

    @Test
    void verifiedPhoneForwardsSuccessWithPasswordCategory() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        correctPassword(false);
        gate.action(h.ctx);
        assertEquals(1, h.count(h.ctxRec, "success"));
        assertArrayEquals(new Object[] {"password"}, h.ctxRec.last("success"));
        assertFalse(h.ctxRec.called("failureChallenge"));
        assertTrue(events.errors.isEmpty());
        assertSame(h.userModel, h.user);
        assertEquals("true", h.notes.get(RsWaGateAuthenticator.NOTE_PASSWORD_VALIDATED));
    }

    @Test
    void notEnrolledRejectedLikeBadPassword() {
        h.user = null;
        h.attrs.put(WaUser.ATTR_PHONE_PENDING, Fixtures.PHONE);
        correctPassword(true);
        gate.action(h.ctx);
        assertRejectedLikeBadPassword("not_enrolled");
        assertNull(h.user, "pengguna dilepas seperti password salah (762 c)");
        assertTrue(h.ctxRec.calls.indexOf("clearUser") < h.ctxRec.calls.indexOf("form"),
                "formulir dirender tanpa pengguna, seperti password salah");
        assertNull(h.notes.get(RsWaGateAuthenticator.NOTE_PASSWORD_VALIDATED));
        assertNull(h.notes.get(RsWaGateAuthenticator.NOTE_REMEMBER_ME), "pilihan rememberMe tidak tersimpan");
        assertFalse(h.formRec.called("setAttribute"), "bukan autentikasi ulang: isian email tetap tampil");
    }

    @Test
    void resetPendingRejectedEvenWithVerifiedPhone() {
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        h.attrs.put(WaUser.ATTR_RESET_PENDING, "1");
        correctPassword(false);
        gate.action(h.ctx);
        assertRejectedLikeBadPassword("reset_pending");
    }

    @Test
    void reauthenticationKeepsUserAndHidesUsername() {
        h.notes.put(RsWaGateAuthenticator.NOTE_USER_SET_BEFORE, "true");
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        h.attrs.put(WaUser.ATTR_RESET_PENDING, "1");
        password(c -> {
            c.getAuthenticationSession().setAuthNote(RsWaGateAuthenticator.NOTE_PASSWORD_VALIDATED, "true");
            c.setUser(h.userModel);
            c.success("password");
        });
        gate.action(h.ctx);
        assertRejectedLikeBadPassword("reset_pending");
        assertFalse(h.ctxRec.called("clearUser"), "autentikasi ulang: pengguna tetap, seperti password salah");
        assertSame(h.userModel, h.user);
        assertTrue(h.formRec.calls.contains("setAttribute"));
        List<Object> attrs = h.formRec.args.stream().filter(a -> a.length == 2).map(a -> a[0]).map(Object.class::cast).toList();
        assertTrue(attrs.containsAll(List.of(LoginFormsProvider.USERNAME_HIDDEN, LoginFormsProvider.REGISTRATION_DISABLED)));
    }

    @Test
    void notesFromBeforeTheAttemptAreRestored() {
        h.notes.put(RsWaGateAuthenticator.NOTE_PASSWORD_VALIDATED, "true");
        h.notes.put(RsWaGateAuthenticator.NOTE_REMEMBER_ME, "true");
        correctPassword(false);
        gate.action(h.ctx);
        assertEquals("true", h.notes.get(RsWaGateAuthenticator.NOTE_PASSWORD_VALIDATED));
        assertEquals("true", h.notes.get(RsWaGateAuthenticator.NOTE_REMEMBER_ME));
    }

    /**
     * N1 review ulang 2aa8d96: detail event sama dengan jalur password salah. Password benar menambah detail remember_me
     * (processRememberMe), password salah tidak; gerbang membuangnya sebelum event galat dikirim, dan hanya menambah
     * rs_wa_gate.
     */
    @Test
    void rejectionEventMatchesWrongPasswordDetails() {
        correctPassword(true);
        gate.action(h.ctx);
        assertEquals(List.of("remove:remember_me", "error:invalid_user_credentials"), events.order);
        assertEquals(List.of("invalid_user_credentials|rs_wa_gate=not_enrolled"), events.errors);
    }

    /** N3: setiap metode AuthenticationFlowContext, termasuk default, dideklarasikan GateFlowContext (tidak diwarisi). */
    @Test
    void gateFlowContextDeclaresEveryContextMethod() {
        List<String> missing = new java.util.ArrayList<>();
        for (java.lang.reflect.Method m : AuthenticationFlowContext.class.getMethods()) {
            try {
                java.lang.reflect.Method d = GateFlowContext.class.getDeclaredMethod(m.getName(), m.getParameterTypes());
                assertEquals(GateFlowContext.class, d.getDeclaringClass());
            } catch (NoSuchMethodException e) {
                missing.add(m.toGenericString());
            }
        }
        assertTrue(missing.isEmpty(), "metode tidak dideklarasikan GateFlowContext: " + missing);
    }

    @Test
    void wrongPasswordPassesThroughUntouched() {
        password(c -> {
            c.failureChallenge(AuthenticationFlowError.INVALID_CREDENTIALS, null);
            c.clearUser();
        });
        gate.action(h.ctx);
        assertEquals(1, h.count(h.ctxRec, "failureChallenge"));
        assertTrue(events.errors.isEmpty(), "gerbang tidak menambah event pada password salah");
        assertTrue(h.formRec.calls.isEmpty(), "gerbang tidak merender apa pun pada password salah");
        assertFalse(h.ctxRec.called("success"));
    }

    @Test
    void successInAuthenticateIsGatedToo() {
        password(c -> {
            c.setUser(h.userModel);
            c.success();
        });
        gate.authenticate(h.ctx);
        assertRejectedLikeBadPassword("not_enrolled");
        h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        h.ctxRec.calls.clear();
        gate.authenticate(h.ctx);
        assertEquals(1, h.count(h.ctxRec, "success"));
        assertEquals(0, h.ctxRec.last("success").length, "sukses tanpa kategori diteruskan tanpa kategori");
    }

    @Test
    void laterOutcomeOverridesTrappedSuccess() {
        password(c -> {
            c.success("password");
            c.challenge(null);
        });
        gate.action(h.ctx);
        assertFalse(h.ctxRec.called("success"));
        assertTrue(events.errors.isEmpty());
    }

    @Test
    void successWithoutUserFailsClosed() {
        password(c -> c.success("password"));
        h.user = null;
        gate.action(h.ctx);
        assertFalse(h.ctxRec.called("success"));
        assertSame(AuthenticationFlowError.UNKNOWN_USER, h.ctxRec.last("failure")[0]);
    }

    @Test
    void closeClosesWrappedAuthenticator() {
        gate.close();
        assertTrue(passwordRec.called("close"));
    }
}
