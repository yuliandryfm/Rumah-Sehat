package id.ruangsehat.keycloak.waotp;

import id.ruangsehat.keycloak.waotp.Fakes.Rec;
import jakarta.ws.rs.core.MultivaluedHashMap;
import java.util.HashMap;
import java.util.Map;
import org.keycloak.authentication.AuthenticationFlowContext;
import org.keycloak.forms.login.LoginFormsProvider;
import org.keycloak.http.HttpRequest;
import org.keycloak.models.AuthenticationExecutionModel;
import org.keycloak.models.AuthenticatorConfigModel;
import org.keycloak.models.RealmModel;
import org.keycloak.models.UserModel;
import org.keycloak.services.managers.BruteForceProtector;
import org.keycloak.sessions.AuthenticationSessionModel;
import org.keycloak.sessions.RootAuthenticationSessionModel;

/** Konteks alur Keycloak tiruan untuk satu permintaan: catatan sesi, pengguna, formulir, realm, parameter POST. */
final class KcHarness {
    static final String EXECUTION_ID = "eksekusi-uji";

    final Map<String, String> notes = new HashMap<>();
    final Map<String, String> attrs = new HashMap<>();
    final MultivaluedHashMap<String, String> params = new MultivaluedHashMap<>();
    final Rec formRec = new Rec();
    final Rec ctxRec = new Rec();
    final Rec realmRec = new Rec();
    final Rec protectorRec = new Rec();
    final LoginFormsProvider form = Fakes.fake(LoginFormsProvider.class, formRec);
    final RealmModel realm;
    final AuthenticationSessionModel session;
    final AuthenticationFlowContext ctx;
    final UserModel userModel = Fakes.user(Fixtures.ACCOUNT, attrs);
    UserModel user = userModel;
    AuthenticatorConfigModel config;
    boolean locked;

    KcHarness() {
        realmRec.on("getName", a -> "korporat").on("isBruteForceProtected", a -> locked);
        realm = Fakes.fake(RealmModel.class, realmRec);
        RootAuthenticationSessionModel root =
                Fakes.fake(RootAuthenticationSessionModel.class, new Rec().on("getId", a -> Fixtures.SESSION));
        session = Fakes.fake(AuthenticationSessionModel.class, new Rec()
                .on("getAuthNote", a -> notes.get((String) a[0]))
                .on("setAuthNote", a -> notes.put((String) a[0], (String) a[1]))
                .on("removeAuthNote", a -> notes.remove((String) a[0]))
                .on("getParentSession", a -> root)
                .on("getTabId", a -> Fixtures.TAB));
        HttpRequest request = Fakes.fake(HttpRequest.class, new Rec().on("getDecodedFormParameters", a -> params));
        protectorRec.on("isTemporarilyDisabled", a -> locked);
        BruteForceProtector protector = Fakes.fake(BruteForceProtector.class, protectorRec);
        AuthenticationExecutionModel execution = new AuthenticationExecutionModel();
        execution.setId(EXECUTION_ID);
        ctxRec.on("getUser", a -> user)
                .on("setUser", a -> {
                    user = (UserModel) a[0];
                    return null;
                })
                .on("clearUser", a -> {
                    user = null;
                    return null;
                })
                .on("getAuthenticationSession", a -> session)
                .on("getRealm", a -> realm)
                .on("form", a -> form)
                .on("getExecution", a -> execution)
                .on("getHttpRequest", a -> request)
                .on("getProtector", a -> protector)
                .on("getAuthenticatorConfig", a -> config);
        ctx = Fakes.fake(AuthenticationFlowContext.class, ctxRec);
    }

    long count(Rec r, String method) {
        return r.calls.stream().filter(method::equals).count();
    }
}
