package id.ruangsehat.keycloak.waotp;

import id.ruangsehat.keycloak.waotp.Fakes.Rec;
import jakarta.ws.rs.core.MultivaluedHashMap;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.stream.Stream;
import org.keycloak.authentication.RequiredActionContext;
import org.keycloak.credential.CredentialInput;
import org.keycloak.credential.CredentialModel;
import org.keycloak.forms.login.LoginFormsProvider;
import org.keycloak.http.HttpRequest;
import org.keycloak.models.DefaultActionTokenKey;
import org.keycloak.models.KeycloakSession;
import org.keycloak.models.RealmModel;
import org.keycloak.models.RequiredActionProviderModel;
import org.keycloak.models.SubjectCredentialManager;
import org.keycloak.models.UserModel;
import org.keycloak.services.managers.BruteForceProtector;
import org.keycloak.sessions.AuthenticationSessionModel;
import org.keycloak.sessions.RootAuthenticationSessionModel;

/** Konteks required action Keycloak tiruan untuk rs-wa-enroll: sesi autentikasi, pengguna, formulir, realm, POST. */
final class EnrollHarness {
    static final String PASSWORD = "Sandi-uji-" + "q".repeat(8);

    final Map<String, String> notes = new HashMap<>();
    final Map<String, String> clientNotes = new HashMap<>();
    final Set<String> sessionActions = new LinkedHashSet<>();
    /** Aksi wajib tingkat pengguna (dipasang admin), terpisah dari aksi sesi. */
    final Set<String> userActions = new LinkedHashSet<>();
    /** Kredensial password tersimpan; null = tanpa password. */
    CredentialModel passwordCredential = credential("kredensial-password-1", 1_700_000_000_000L);
    final Map<String, String> attrs = new HashMap<>();
    final MultivaluedHashMap<String, String> params = new MultivaluedHashMap<>();
    final Rec formRec = new Rec();
    final Rec ctxRec = new Rec();
    final Rec protectorRec = new Rec();
    final Rec userRec = new Rec();
    final LoginFormsProvider form = Fakes.fake(LoginFormsProvider.class, formRec);
    final RealmModel realm;
    final AuthenticationSessionModel session;
    final RequiredActionContext ctx;
    final UserModel user;
    final Notifier notifier = new Notifier();
    final Events events = new Events();
    boolean locked;
    boolean enabled = true;
    boolean emailVerified = true;
    boolean recoveryCodesEnabled = true;
    /** Nama realm (B48-T2: korporat dan pasien dilayani). */
    String realmName = "korporat";
    /** Atribut realm ({@link WaRealm#ATTR_RECOVERY_CODES}). */
    final Map<String, String> realmAttrs = new HashMap<>();

    EnrollHarness() {
        realm = Fakes.fake(RealmModel.class, new Rec()
                .on("getName", a -> realmName)
                .on("getAttribute", a -> a.length == 1 ? realmAttrs.get((String) a[0]) : null)
                .on("isBruteForceProtected", a -> true)
                .on("getRequiredActionProviderByAlias", a -> {
                    RequiredActionProviderModel m = new RequiredActionProviderModel();
                    m.setAlias((String) a[0]);
                    m.setEnabled(recoveryCodesEnabled);
                    return RsWaEnrollAction.RECOVERY_CODES_ACTION.equals(a[0]) ? m : null;
                }));
        RootAuthenticationSessionModel root =
                Fakes.fake(RootAuthenticationSessionModel.class, new Rec().on("getId", a -> Fixtures.SESSION));
        session = Fakes.fake(AuthenticationSessionModel.class, new Rec()
                .on("getAuthNote", a -> notes.get((String) a[0]))
                .on("setAuthNote", a -> notes.put((String) a[0], (String) a[1]))
                .on("removeAuthNote", a -> notes.remove((String) a[0]))
                .on("getClientNote", a -> clientNotes.get((String) a[0]))
                .on("setClientNote", a -> clientNotes.put((String) a[0], (String) a[1]))
                .on("removeClientNote", a -> clientNotes.remove((String) a[0]))
                .on("getRequiredActions", a -> new LinkedHashSet<>(sessionActions))
                .on("addRequiredAction", a -> sessionActions.add(String.valueOf(a[0])))
                .on("removeRequiredAction", a -> sessionActions.remove(String.valueOf(a[0])))
                .on("getParentSession", a -> root)
                .on("getTabId", a -> Fixtures.TAB));
        SubjectCredentialManager creds = Fakes.fake(SubjectCredentialManager.class, new Rec().on("isValid", a -> {
            Object x = a[0];
            CredentialInput in = x instanceof CredentialInput[] arr ? arr[0] : (CredentialInput) ((List<?>) x).get(0);
            return "password".equals(in.getType()) && PASSWORD.equals(in.getChallengeResponse());
        }).on("getStoredCredentialsByTypeStream", a -> "password".equals(a[0]) && passwordCredential != null
                ? Stream.of(passwordCredential) : Stream.empty()));
        userRec.on("getId", a -> Fixtures.ACCOUNT)
                .on("getFirstAttribute", a -> attrs.get((String) a[0]))
                .on("setSingleAttribute", a -> attrs.put((String) a[0], (String) a[1]))
                .on("removeAttribute", a -> attrs.remove((String) a[0]))
                .on("isEnabled", a -> enabled)
                .on("isEmailVerified", a -> emailVerified)
                .on("credentialManager", a -> creds)
                .on("getRequiredActionsStream", a -> new LinkedHashSet<>(userActions).stream())
                .on("removeRequiredAction", a -> {
                    userActions.remove(String.valueOf(a[0]));
                    return null;
                });
        user = Fakes.fake(UserModel.class, userRec);
        protectorRec.on("isTemporarilyDisabled", a -> locked);
        BruteForceProtector protector = Fakes.fake(BruteForceProtector.class, protectorRec);
        KeycloakSession ks = Fakes.fake(KeycloakSession.class, new Rec()
                .on("getProvider", a -> a[0] == BruteForceProtector.class ? protector : null));
        HttpRequest request = Fakes.fake(HttpRequest.class, new Rec().on("getDecodedFormParameters", a -> params));
        ctxRec.on("getUser", a -> user)
                .on("getAuthenticationSession", a -> session)
                .on("getRealm", a -> realm)
                .on("getSession", a -> ks)
                .on("form", a -> form)
                .on("getHttpRequest", a -> request);
        ctx = Fakes.fake(RequiredActionContext.class, ctxRec);
    }

    /**
     * Sesi tautan seperti sesudah token aksi ditangani: catatan ACTION_TOKEN_USER, kunci token aksi
     * ({@code INVALIDATE_ACTION_TOKEN}, berlaku satu jam lagi), dan aksi sesi.
     */
    EnrollHarness link(String... actions) {
        notes.put(DefaultActionTokenKey.ACTION_TOKEN_USER_ID, Fixtures.ACCOUNT);
        tokenKey(Fixtures.ACCOUNT, org.keycloak.common.util.Time.currentTimeMillis() / 1000 + 3600L);
        sessionActions.addAll(List.of(actions));
        return this;
    }

    /** Kunci token aksi berformat Keycloak 26.8.2 {@code base64(userId).exp.nonce.actionId}. */
    EnrollHarness tokenKey(String userId, long expSeconds) {
        notes.put(RsWaEnrollAction.NOTE_ACTION_TOKEN_KEY,
                java.util.Base64.getEncoder().encodeToString(userId.getBytes(java.nio.charset.StandardCharsets.UTF_8))
                        + "." + expSeconds + "." + java.util.UUID.randomUUID() + ".execute-actions");
        return this;
    }

    static CredentialModel credential(String id, long createdDate) {
        CredentialModel c = new CredentialModel();
        c.setId(id);
        c.setType("password");
        c.setCreatedDate(createdDate);
        return c;
    }

    RsWaEnrollAction action(OtpEngine engine) {
        return new RsWaEnrollAction(engine, notifier, events);
    }

    /** Satu kiriman formulir baru (parameter sebelumnya dibuang). */
    void post(String... kv) {
        params.clear();
        for (int i = 0; i < kv.length; i += 2) {
            params.add(kv[i], kv[i + 1]);
        }
    }

    String step() {
        Object[] a = lastAttribute(RsWaEnrollAction.ATTR_STEP);
        return a == null ? null : (String) a[1];
    }

    /** Argumen setAttribute terakhir dengan nama itu, atau null. */
    Object[] lastAttribute(String name) {
        for (int i = formRec.calls.size() - 1; i >= 0; i--) {
            if (formRec.calls.get(i).equals("setAttribute") && name.equals(formRec.args.get(i)[0])) {
                return formRec.args.get(i);
            }
        }
        return null;
    }

    long count(Rec r, String method) {
        return r.calls.stream().filter(method::equals).count();
    }

    static final class Notifier implements EnrollNotifier {
        final List<String> calls = new ArrayList<>();
        boolean ok = true;

        @Override
        public boolean bound(KeycloakSession session, RealmModel realm, UserModel user, String hint, boolean recovery) {
            calls.add(hint + (recovery ? "|pemulihan" : "|aktivasi"));
            return ok;
        }
    }

    static final class Events implements EnrollEvents {
        final List<String> errors = new ArrayList<>();
        final List<String> bound = new ArrayList<>();

        @Override
        public void error(RequiredActionContext ctx, UserModel user, String detail, String error) {
            errors.add(error + "|" + detail);
        }

        @Override
        public void bound(RequiredActionContext ctx, UserModel user, String mode) {
            bound.add(mode);
        }
    }
}
