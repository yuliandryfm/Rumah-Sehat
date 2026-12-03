package id.ruangsehat.keycloak.waotp;

import jakarta.ws.rs.core.Response;
import jakarta.ws.rs.core.UriInfo;
import java.net.URI;
import java.util.List;
import org.keycloak.authentication.AuthenticationFlowContext;
import org.keycloak.authentication.AuthenticationFlowError;
import org.keycloak.authentication.AuthenticationSelectionOption;
import org.keycloak.authentication.FlowStatus;
import org.keycloak.common.ClientConnection;
import org.keycloak.events.EventBuilder;
import org.keycloak.forms.login.LoginFormsProvider;
import org.keycloak.http.HttpRequest;
import org.keycloak.models.AuthenticationExecutionModel;
import org.keycloak.models.AuthenticationFlowModel;
import org.keycloak.models.AuthenticatorConfigModel;
import org.keycloak.models.KeycloakSession;
import org.keycloak.models.RealmModel;
import org.keycloak.models.UserModel;
import org.keycloak.models.UserSessionModel;
import org.keycloak.models.utils.FormMessage;
import org.keycloak.services.managers.BruteForceProtector;
import org.keycloak.sessions.AuthenticationSessionModel;

/**
 * Konteks alur untuk autentikator password bawaan di dalam {@code rs-wa-gate} (KEPUTUSAN-796): semua panggilan
 * diteruskan ke konteks Keycloak, kecuali {@code success}, yang ditahan sampai gerbang memutuskan. Dengan begitu sukses
 * yang ditolak gerbang tidak pernah mencapai Keycloak (status eksekusi, kredensial {@code password} di sesi). Kelas
 * eksplisit, bukan proxy dinamis, supaya perubahan antarmuka di versi Keycloak berikutnya gagal saat kompilasi.
 */
final class GateFlowContext implements AuthenticationFlowContext {
    private final AuthenticationFlowContext ctx;
    private boolean succeeded;
    private String credentialType;

    GateFlowContext(AuthenticationFlowContext ctx) {
        this.ctx = ctx;
    }

    boolean succeeded() {
        return succeeded;
    }

    /** Meneruskan sukses yang ditahan, dengan kategori kredensial yang sama. */
    void forwardSuccess() {
        if (credentialType == null) {
            ctx.success();
        } else {
            ctx.success(credentialType);
        }
    }

    @Override
    public void success() {
        succeeded = true;
        credentialType = null;
    }

    @Override
    public void success(String credentialType) {
        succeeded = true;
        this.credentialType = credentialType;
    }

    // Hasil lain membatalkan sukses yang mungkin sudah ditahan: yang terakhir menang, seperti AuthenticationProcessor.
    @Override
    public void failure(AuthenticationFlowError error) {
        succeeded = false;
        ctx.failure(error);
    }

    @Override
    public void failure(AuthenticationFlowError error, Response response) {
        succeeded = false;
        ctx.failure(error, response);
    }

    @Override
    public void failure(AuthenticationFlowError error, Response response, String eventDetails, String userErrorMessage) {
        succeeded = false;
        ctx.failure(error, response, eventDetails, userErrorMessage);
    }

    @Override
    public void challenge(Response challenge) {
        succeeded = false;
        ctx.challenge(challenge);
    }

    @Override
    public void forceChallenge(Response challenge) {
        succeeded = false;
        ctx.forceChallenge(challenge);
    }

    @Override
    public void failureChallenge(AuthenticationFlowError error, Response challenge) {
        succeeded = false;
        ctx.failureChallenge(error, challenge);
    }

    @Override
    public void attempted() {
        succeeded = false;
        ctx.attempted();
    }

    @Override
    public void cancelLogin() {
        succeeded = false;
        ctx.cancelLogin();
    }

    @Override
    public void resetFlow() {
        succeeded = false;
        ctx.resetFlow();
    }

    @Override
    public void resetFlow(Runnable afterResetListener) {
        succeeded = false;
        ctx.resetFlow(afterResetListener);
    }

    @Override
    public void fork() {
        succeeded = false;
        ctx.fork();
    }

    @Override
    public void forkWithSuccessMessage(FormMessage message) {
        succeeded = false;
        ctx.forkWithSuccessMessage(message);
    }

    @Override
    public void forkWithErrorMessage(FormMessage message) {
        succeeded = false;
        ctx.forkWithErrorMessage(message);
    }

    // Selebihnya diteruskan apa adanya.
    @Override
    public UserModel getUser() {
        return ctx.getUser();
    }

    @Override
    public void setUser(UserModel user) {
        ctx.setUser(user);
    }

    @Override
    public List<AuthenticationSelectionOption> getAuthenticationSelections() {
        return ctx.getAuthenticationSelections();
    }

    @Override
    public void setAuthenticationSelections(List<AuthenticationSelectionOption> selections) {
        ctx.setAuthenticationSelections(selections);
    }

    @Override
    public void clearUser() {
        ctx.clearUser();
    }

    @Override
    public void attachUserSession(UserSessionModel userSession) {
        ctx.attachUserSession(userSession);
    }

    @Override
    public AuthenticationSessionModel getAuthenticationSession() {
        return ctx.getAuthenticationSession();
    }

    @Override
    public String getFlowPath() {
        return ctx.getFlowPath();
    }

    @Override
    public LoginFormsProvider form() {
        return ctx.form();
    }

    @Override
    public URI getActionUrl(String code) {
        return ctx.getActionUrl(code);
    }

    @Override
    public URI getActionTokenUrl(String tokenString) {
        return ctx.getActionTokenUrl(tokenString);
    }

    @Override
    public URI getRefreshExecutionUrl() {
        return ctx.getRefreshExecutionUrl();
    }

    @Override
    public URI getRefreshUrl(boolean authSessionIdParam) {
        return ctx.getRefreshUrl(authSessionIdParam);
    }

    @Override
    public EventBuilder getEvent() {
        return ctx.getEvent();
    }

    @Override
    public EventBuilder newEvent() {
        return ctx.newEvent();
    }

    @Override
    public AuthenticationExecutionModel getExecution() {
        return ctx.getExecution();
    }

    @Override
    public AuthenticationFlowModel getTopLevelFlow() {
        return ctx.getTopLevelFlow();
    }

    @Override
    public RealmModel getRealm() {
        return ctx.getRealm();
    }

    @Override
    public ClientConnection getConnection() {
        return ctx.getConnection();
    }

    @Override
    public UriInfo getUriInfo() {
        return ctx.getUriInfo();
    }

    @Override
    public KeycloakSession getSession() {
        return ctx.getSession();
    }

    @Override
    public HttpRequest getHttpRequest() {
        return ctx.getHttpRequest();
    }

    @Override
    public BruteForceProtector getProtector() {
        return ctx.getProtector();
    }

    @Override
    public AuthenticatorConfigModel getAuthenticatorConfig() {
        return ctx.getAuthenticatorConfig();
    }

    @Override
    public FormMessage getForwardedErrorMessage() {
        return ctx.getForwardedErrorMessage();
    }

    @Override
    public FormMessage getForwardedSuccessMessage() {
        return ctx.getForwardedSuccessMessage();
    }

    @Override
    public FormMessage getForwardedInfoMessage() {
        return ctx.getForwardedInfoMessage();
    }

    @Override
    public void setForwardedInfoMessage(String message, Object... parameters) {
        ctx.setForwardedInfoMessage(message, parameters);
    }

    @Override
    public String generateAccessCode() {
        return ctx.generateAccessCode();
    }

    @Override
    public AuthenticationExecutionModel.Requirement getCategoryRequirementFromCurrentFlow(String authenticatorCategory) {
        return ctx.getCategoryRequirementFromCurrentFlow(authenticatorCategory);
    }

    @Override
    public FlowStatus getStatus() {
        return ctx.getStatus();
    }

    @Override
    public AuthenticationFlowError getError() {
        return ctx.getError();
    }

    @Override
    public String getEventDetails() {
        return ctx.getEventDetails();
    }

    @Override
    public String getUserErrorMessage() {
        return ctx.getUserErrorMessage();
    }
}
