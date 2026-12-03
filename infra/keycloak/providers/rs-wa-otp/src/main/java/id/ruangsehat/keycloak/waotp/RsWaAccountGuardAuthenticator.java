package id.ruangsehat.keycloak.waotp;

import jakarta.ws.rs.core.Response;
import java.time.Instant;
import java.util.Locale;
import java.util.function.LongSupplier;
import org.keycloak.authentication.AuthenticationFlowContext;
import org.keycloak.authentication.AuthenticationFlowError;
import org.keycloak.authentication.Authenticator;
import org.keycloak.common.util.Time;
import org.keycloak.events.Errors;
import org.keycloak.models.AuthenticatorConfigModel;
import org.keycloak.models.KeycloakSession;
import org.keycloak.models.RealmModel;
import org.keycloak.models.UserModel;

/**
 * Penjaga akun {@code rs-wa-account-guard} (B7, amandemen ADR-032 butir 2, KEPUTUSAN-837; A32-T6).
 *
 * <ul>
 *   <li>Mode {@code session} (alur browser, sesudah identifikasi cookie SSO atau formulir, sebelum aksi wajib dan
 *       {@code kc_action}): akun tanpa nomor terverifikasi atau yang sedang pemulihan ditolak, juga lewat cookie SSO
 *       (TD-178, TD-182).
 *   <li>Mode {@code reset} (alur atur ulang password, sesudah langkah email): sama, ditambah penolakan selama {@link
 *       OtpPolicy#RECOVERY_RESET_BLOCK} sesudah pemulihan nomor (B1), sehingga tidak pernah ada halaman 400 pembeda
 *       pendaftaran (syarat (3)) dan undangan kedaluwarsa tidak hidup lagi (TD-192 K1).
 * </ul>
 *
 * Keputusan di {@link WaUser#guard}; konfigurasi tidak ada atau mode tak dikenal = tolak. Penolakan selalu satu halaman
 * per mode; kelas alasan hanya di detail event {@code rs_wa_guard}. Penjaga tidak mencabut sesi (A32-T13/T14) dan tidak
 * dihitung brute force (kategori referensi sendiri, {@link RsWaAccountGuardAuthenticatorFactory#getReferenceCategory}).
 */
final class RsWaAccountGuardAuthenticator implements Authenticator {
    static final String CONFIG_MODE = "rs-wa-guard-mode";
    static final String EVENT_REASON = "rs_wa_guard";
    static final String MSG_SESSION = "rsWaGuardSesiDitolak";
    static final String MSG_RESET = "rsWaGuardResetDitolak";

    private final AuthEvents events;
    private final LongSupplier clock;

    RsWaAccountGuardAuthenticator() {
        this(AuthEvents.KEYCLOAK, Time::currentTimeMillis);
    }

    RsWaAccountGuardAuthenticator(AuthEvents events, LongSupplier clock) {
        this.events = events;
        this.clock = clock;
    }

    @Override
    public void authenticate(AuthenticationFlowContext ctx) {
        UserModel user = ctx.getUser();
        String mode = mode(ctx.getAuthenticatorConfig());
        WaUser.GuardDecision d = user == null ? WaUser.GuardDecision.NOT_ENROLLED
                : WaUser.guard(mode, user::getFirstAttribute, Instant.ofEpochMilli(clock.getAsLong()));
        if (d == WaUser.GuardDecision.ALLOW) {
            ctx.success();
            return;
        }
        events.error(ctx, user, EVENT_REASON, d.name().toLowerCase(Locale.ROOT), Errors.ACCESS_DENIED);
        String msg = WaUser.GUARD_RESET.equals(mode) ? MSG_RESET : MSG_SESSION;
        ctx.failure(AuthenticationFlowError.ACCESS_DENIED, ctx.form().setError(msg).createErrorPage(Response.Status.FORBIDDEN));
    }

    static String mode(AuthenticatorConfigModel config) {
        return config == null || config.getConfig() == null ? null : config.getConfig().get(CONFIG_MODE);
    }

    /** Tanpa formulir: kiriman ke halaman penolakan ditolak lagi dengan keputusan yang sama. */
    @Override
    public void action(AuthenticationFlowContext ctx) {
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
