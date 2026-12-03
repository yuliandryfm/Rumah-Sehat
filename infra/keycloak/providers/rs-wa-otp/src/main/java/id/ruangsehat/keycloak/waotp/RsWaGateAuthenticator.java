package id.ruangsehat.keycloak.waotp;

import java.io.IOException;
import java.util.Locale;
import java.util.Set;
import org.keycloak.authentication.AuthenticationFlowContext;
import org.keycloak.authentication.Authenticator;
import org.keycloak.events.Errors;
import org.keycloak.models.KeycloakSession;
import org.keycloak.models.RealmModel;
import org.keycloak.models.UserModel;
import org.keycloak.models.utils.FormMessage;
import org.keycloak.sessions.AuthenticationSessionModel;
import org.keycloak.util.JsonSerialization;

/**
 * Gerbang penolakan seragam {@code rs-wa-gate} (KEPUTUSAN-762), REQUIRED sesudah password: akun tanpa
 * {@code rs_wa_phone} terverifikasi atau dengan {@code rs_wa_reset_pending} ditolak persis seperti password salah.
 *
 * <ul>
 *   <li>(a) Alur diulang dari awal ({@code resetFlow}); formulir password yang sama dirender oleh autentikator password
 *       dengan pesan {@code invalidUserMessage} di field {@code password}, sehingga status, templat, kunci pesan, dan
 *       parameter {@code execution} sama dengan password salah, tidak menunjuk gerbang.
 *   <li>(b) Dihitung brute force sebagai kategori {@code password}, sama dengan password salah.
 *   <li>(c) {@code resetFlow} menghapus pengguna, status eksekusi, dan catatan sesi.
 *   <li>(d) Alasan hanya di detail event {@code rs_wa_gate}, tanpa nomor.
 *   <li>(e) {@code isUserSetupAllowed} false dan {@code configuredFor} selalu true: halaman 400
 *       CREDENTIAL_SETUP_REQUIRED tidak pernah tercapai.
 * </ul>
 *
 * <p>Pesan diteruskan lewat catatan sesi {@value #FORWARDED_ERROR_NOTE}, nama internal {@code AuthenticationProcessor}
 * Keycloak 26.8.2 (kelas {@code ForwardedFormMessageStore}); wajib diperiksa ulang setiap naik versi Keycloak, dan
 * {@code keycloak-check} gagal bila pesan tidak tampil.
 */
final class RsWaGateAuthenticator implements Authenticator {
    static final String FORWARDED_ERROR_NOTE = "fwMessageError";
    static final String EVENT_REASON = "rs_wa_gate";
    static final String FIELD_PASSWORD = "password";
    static final String MSG_INVALID_USER = "invalidUserMessage";
    /** Kategori brute force password salah ({@code PasswordCredentialModel.TYPE}). */
    static final String PASSWORD_CATEGORY = "password";

    @Override
    public void authenticate(AuthenticationFlowContext ctx) {
        UserModel user = ctx.getUser();
        WaUser.GateDecision d = WaUser.gate(user::getFirstAttribute);
        if (d == WaUser.GateDecision.ALLOW) {
            ctx.success();
            return;
        }
        ctx.getEvent().user(user).detail(EVENT_REASON, d.name().toLowerCase(Locale.ROOT))
                .error(Errors.INVALID_USER_CREDENTIALS);
        RealmModel realm = ctx.getRealm();
        if (realm.isBruteForceProtected()) {
            ctx.getProtector().failedLogin(realm, user, ctx.getConnection(), ctx.getUriInfo(), Set.of(PASSWORD_CATEGORY));
        }
        String message = forwardedMessage();
        AuthenticationSessionModel as = ctx.getAuthenticationSession();
        ctx.resetFlow(() -> as.setAuthNote(FORWARDED_ERROR_NOTE, message));
    }

    static String forwardedMessage() {
        try {
            return JsonSerialization.writeValueAsString(new FormMessage(FIELD_PASSWORD, MSG_INVALID_USER));
        } catch (IOException e) {
            throw new IllegalStateException("FormMessage tidak dapat diserialisasi", e);
        }
    }

    @Override
    public void action(AuthenticationFlowContext ctx) {
        // Gerbang tidak pernah menampilkan formulir; aksi apa pun diperlakukan seperti kedatangan pertama.
        authenticate(ctx);
    }

    @Override
    public boolean requiresUser() {
        return true;
    }

    @Override
    public boolean configuredFor(KeycloakSession session, RealmModel realm, UserModel user) {
        return true;
    }

    @Override
    public void setRequiredActions(KeycloakSession session, RealmModel realm, UserModel user) {}

    @Override
    public void close() {}
}
