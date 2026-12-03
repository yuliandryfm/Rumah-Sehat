package id.ruangsehat.keycloak.waotp;

import java.lang.System.Logger.Level;
import java.util.Locale;
import java.util.function.Consumer;
import org.keycloak.authentication.AuthenticationFlowContext;
import org.keycloak.authentication.AuthenticationFlowError;
import org.keycloak.authentication.Authenticator;
import org.keycloak.common.Profile;
import org.keycloak.events.Details;
import org.keycloak.events.Errors;
import org.keycloak.forms.login.LoginFormsProvider;
import org.keycloak.models.KeycloakSession;
import org.keycloak.models.RealmModel;
import org.keycloak.models.UserModel;
import org.keycloak.models.WebAuthnPolicy;
import org.keycloak.models.utils.FormMessage;
import org.keycloak.sessions.AuthenticationSessionModel;

/**
 * Formulir password dengan gerbang nomor WhatsApp {@code rs-wa-gate} (KEPUTUSAN-762, KEPUTUSAN-796). Menggantikan
 * {@code auth-username-password-form} di alur: autentikator password bawaan Keycloak dijalankan apa adanya (dibungkus,
 * bukan disalin), dan sesudah password valid gerbang memeriksa akun. Akun tanpa {@code rs_wa_phone} terverifikasi atau
 * dengan {@code rs_wa_reset_pending} ditolak persis seperti password salah:
 *
 * <ul>
 *   <li>(a) Sukses autentikator bawaan ditahan ({@link GateFlowContext}); penolakan meniru {@code badPasswordHandler}
 *       Keycloak 26.8.2 ({@code AbstractUsernameFormAuthenticator}) pada permintaan POST yang sama: formulir dari
 *       {@code context.form()} (isian dari POST, termasuk {@code rememberMe}), eksekusi dan action URL milik eksekusi
 *       ini, galat {@code invalidUserMessage} di field {@code password}, atribut {@code usernameHidden} pada autentikasi
 *       ulang. Tidak ada {@code resetFlow}, sehingga {@code login_hint} dan cookie {@code KEYCLOAK_REMEMBER_ME} tidak
 *       menimpa isian (temuan F1 review keamanan 96090bc).
 *   <li>(b) {@code failureChallenge}: dihitung brute force oleh Keycloak dengan kategori referensi {@code password},
 *       sama dengan password salah.
 *   <li>(c) Pengguna dilepas ({@code clearUser}) kecuali pada autentikasi ulang, persis seperti password salah; catatan
 *       {@code PASSWORD_VALIDATED} dan {@code remember_me} dikembalikan ke nilai sebelum percobaan; kredensial
 *       {@code password} tidak tercatat di sesi karena sukses tidak pernah diteruskan.
 *   <li>(d) Alasan hanya di detail event {@code rs_wa_gate}, tanpa nomor.
 *   <li>(e) {@code isUserSetupAllowed} false dan {@code configuredFor} selalu true.
 * </ul>
 *
 * <p>Nama catatan dan pesan di bawah adalah konstanta {@code keycloak-services} 26.8.2 (modul itu tidak ada di classpath
 * kompilasi provider); wajib diperiksa ulang setiap naik versi Keycloak, dan {@code keycloak-check} membandingkan DOM
 * lengkap kedua jalur (TD-177).
 */
final class RsWaGateAuthenticator implements Authenticator {
    static final String EVENT_REASON = "rs_wa_gate";
    static final String FIELD_PASSWORD = "password";
    /** {@code Messages.INVALID_USER}. */
    static final String MSG_INVALID_USER = "invalidUserMessage";
    /** {@code AbstractUsernameFormAuthenticator.USER_SET_BEFORE_USERNAME_PASSWORD_AUTH} (autentikasi ulang). */
    static final String NOTE_USER_SET_BEFORE = "USER_SET_BEFORE_USERNAME_PASSWORD_AUTH";
    /** {@code AuthenticationManager.PASSWORD_VALIDATED}. */
    static final String NOTE_PASSWORD_VALIDATED = "PASSWORD_VALIDATED";
    /** Catatan pilihan rememberMe ({@code AuthenticatorUtils.processRememberMe}). */
    static final String NOTE_REMEMBER_ME = Details.REMEMBER_ME;

    private static final System.Logger LOG = System.getLogger(RsWaGateAuthenticator.class.getName());

    private final Authenticator password;
    private final AuthEvents events;

    /** @param password autentikator bawaan {@code auth-username-password-form} untuk sesi ini */
    RsWaGateAuthenticator(Authenticator password) {
        this(password, AuthEvents.KEYCLOAK);
    }

    RsWaGateAuthenticator(Authenticator password, AuthEvents events) {
        this.password = password;
        this.events = events;
    }

    @Override
    public void authenticate(AuthenticationFlowContext ctx) {
        run(ctx, password::authenticate);
    }

    @Override
    public void action(AuthenticationFlowContext ctx) {
        run(ctx, password::action);
    }

    private void run(AuthenticationFlowContext ctx, Consumer<AuthenticationFlowContext> step) {
        if (passkeysEnabled(ctx.getRealm())) {
            // Password salah dengan passkeys merender data WebAuthn yang tidak dapat ditiru di sini: gagal-tertutup.
            LOG.log(Level.ERROR, "rs-wa-gate: passkeys aktif di realm; tidak didukung, login ditolak");
            ctx.failure(AuthenticationFlowError.INTERNAL_ERROR);
            return;
        }
        AuthenticationSessionModel as = ctx.getAuthenticationSession();
        String passwordValidated = as.getAuthNote(NOTE_PASSWORD_VALIDATED);
        String rememberMe = as.getAuthNote(NOTE_REMEMBER_ME);
        GateFlowContext trap = new GateFlowContext(ctx);
        step.accept(trap);
        if (!trap.succeeded()) {
            return;
        }
        UserModel user = ctx.getUser();
        if (user == null) {
            ctx.failure(AuthenticationFlowError.UNKNOWN_USER);
            return;
        }
        WaUser.GateDecision d = WaUser.gate(user::getFirstAttribute);
        if (d == WaUser.GateDecision.ALLOW) {
            trap.forwardSuccess();
            return;
        }
        reject(ctx, user, d, passwordValidated, rememberMe);
    }

    /** Padanan {@code badPasswordHandler(context, user, clearUser, false)} Keycloak 26.8.2. */
    private void reject(AuthenticationFlowContext ctx, UserModel user, WaUser.GateDecision d,
            String passwordValidated, String rememberMe) {
        AuthenticationSessionModel as = ctx.getAuthenticationSession();
        // Password benar sudah menambah detail remember_me (processRememberMe); password salah tidak pernah (N1 review
        // ulang 2aa8d96). Dibuang supaya event sama dengan password salah, selain detail rs_wa_gate.
        events.removeDetail(ctx, NOTE_REMEMBER_ME);
        events.error(ctx, user, EVENT_REASON, d.name().toLowerCase(Locale.ROOT), Errors.INVALID_USER_CREDENTIALS);
        restore(as, NOTE_PASSWORD_VALIDATED, passwordValidated);
        restore(as, NOTE_REMEMBER_ME, rememberMe);
        boolean reauthentication = Boolean.parseBoolean(as.getAuthNote(NOTE_USER_SET_BEFORE));
        if (!reauthentication) {
            // Password salah tidak pernah menetapkan pengguna: formulir dirender tanpa pengguna.
            ctx.clearUser();
        }
        LoginFormsProvider form = ctx.form();
        if (reauthentication) {
            form.setAttribute(LoginFormsProvider.USERNAME_HIDDEN, true);
            form.setAttribute(LoginFormsProvider.REGISTRATION_DISABLED, true);
        }
        form.setExecution(ctx.getExecution().getId());
        form.addError(new FormMessage(FIELD_PASSWORD, MSG_INVALID_USER));
        ctx.failureChallenge(AuthenticationFlowError.INVALID_CREDENTIALS, form.createLoginUsernamePassword());
    }

    private static void restore(AuthenticationSessionModel as, String note, String value) {
        if (value == null) {
            as.removeAuthNote(note);
        } else {
            as.setAuthNote(note, value);
        }
    }

    /** Padanan {@code WebAuthnConditionalUIAuthenticator.isPasskeysEnabled} Keycloak 26.8.2. */
    static boolean passkeysEnabled(RealmModel realm) {
        WebAuthnPolicy p = realm == null ? null : realm.getWebAuthnPolicyPasswordless();
        return p != null && Boolean.TRUE.equals(p.isPasskeysEnabled()) && Profile.isFeatureEnabled(Profile.Feature.PASSKEYS);
    }

    @Override
    public boolean requiresUser() {
        return false;
    }

    @Override
    public boolean configuredFor(KeycloakSession session, RealmModel realm, UserModel user) {
        return true;
    }

    @Override
    public void setRequiredActions(KeycloakSession session, RealmModel realm, UserModel user) {}

    @Override
    public void close() {
        password.close();
    }
}
