package id.ruangsehat.keycloak.waotp;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.ServiceLoader;
import java.util.Set;
import java.util.TreeSet;
import java.util.logging.Handler;
import java.util.logging.Level;
import java.util.logging.LogRecord;
import java.util.logging.Logger;
import org.junit.jupiter.api.AfterEach;
import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;
import org.keycloak.authentication.AuthenticatorFactory;
import org.keycloak.authentication.RequiredActionFactory;
import org.keycloak.models.AuthenticationExecutionModel;
import org.keycloak.models.AuthenticationExecutionModel.Requirement;

/**
 * rs-wa-default-2fa (TD-204, KEPUTUSAN-872–876): aturan target F4, catatan hanya di authenticate(), WARNING konstan, dan
 * pendaftaran ServiceLoader keempat factory autentikator (F1 e review TD-204).
 */
class RsWaDefaultSecondFactorTest {
    private static final String SELF = "eks-default";
    private static final String PARENT = "alur-forms";
    private static final String SUB = "alur-2fa";
    private static final String WA = "eks-wa";
    private static final String RC = "eks-rc";

    private final List<String> lines = new ArrayList<>();
    private final Logger root = Logger.getLogger("id.ruangsehat.keycloak.waotp");
    private final Handler handler = new Handler() {
        @Override
        public void publish(LogRecord r) {
            lines.add(r.getParameters() == null ? r.getMessage() : java.text.MessageFormat.format(r.getMessage(), r.getParameters()));
        }

        @Override
        public void flush() {}

        @Override
        public void close() {}
    };

    @BeforeEach
    void attach() {
        root.setLevel(Level.ALL);
        root.addHandler(handler);
    }

    @AfterEach
    void detach() {
        root.removeHandler(handler);
    }

    // ------------------------------------------------------------------------------------------- susunan alur

    private static AuthenticationExecutionModel exec(String id, String parent, String authenticator, Requirement req, int prio) {
        AuthenticationExecutionModel e = new AuthenticationExecutionModel();
        e.setId(id);
        e.setParentFlow(parent);
        e.setAuthenticator(authenticator);
        e.setRequirement(req);
        e.setPriority(prio);
        return e;
    }

    private static AuthenticationExecutionModel flow(String id, String parent, String flowId, Requirement req, int prio) {
        AuthenticationExecutionModel e = exec(id, parent, null, req, prio);
        e.setAuthenticatorFlow(true);
        e.setFlowId(flowId);
        return e;
    }

    /**
     * Susunan umum untuk aturan target: gerbang, rs-wa-default-2fa, subalur rs-wa-2fa {kode WhatsApp, kode pemulihan}.
     * Realm korporat menaruh rs-wa-default-2fa sebagai anak pertama pembungkus (KEPUTUSAN-876), lihat
     * {@link #wrapperLayoutOfTheRealm}.
     */
    private static Map<String, List<AuthenticationExecutionModel>> korporat() {
        Map<String, List<AuthenticationExecutionModel>> m = new HashMap<>();
        m.put(PARENT, new ArrayList<>(List.of(
                exec("eks-gate", PARENT, "rs-wa-gate", Requirement.REQUIRED, 10),
                exec(SELF, PARENT, RsWaDefaultSecondFactorAuthenticatorFactory.ID, Requirement.REQUIRED, 15),
                flow("eks-2fa", PARENT, SUB, Requirement.REQUIRED, 20))));
        m.put(SUB, new ArrayList<>(List.of(
                exec(WA, SUB, RsWaOtpFormAuthenticatorFactory.ID, Requirement.ALTERNATIVE, 10),
                exec(RC, SUB, "auth-recovery-authn-code-form", Requirement.ALTERNATIVE, 20))));
        return m;
    }

    private static KcHarness harness(Map<String, List<AuthenticationExecutionModel>> flows, boolean phone) {
        KcHarness h = new KcHarness();
        if (phone) {
            h.attrs.put(WaUser.ATTR_PHONE, Fixtures.PHONE);
        }
        h.realmRec.on("getAuthenticationExecutionsStream",
                a -> flows.getOrDefault((String) a[0], List.of()).stream());
        AuthenticationExecutionModel self = flows.get(PARENT).stream().filter(e -> SELF.equals(e.getId())).findFirst()
                .orElse(exec(SELF, PARENT, RsWaDefaultSecondFactorAuthenticatorFactory.ID, Requirement.REQUIRED, 15));
        h.ctxRec.on("getExecution", a -> self);
        return h;
    }

    private void run(KcHarness h) {
        new RsWaDefaultSecondFactorAuthenticator().authenticate(h.ctx);
        assertTrue(h.ctxRec.called("success"), "selalu success");
        assertFalse(h.ctxRec.called("failure") || h.ctxRec.called("challenge") || h.ctxRec.called("failureChallenge"),
                "tidak pernah gagal atau menantang");
    }

    @Test
    void writesTheWhatsAppExecutionOfTheNextSubflow() {
        KcHarness h = harness(korporat(), true);
        run(h);
        assertEquals(Map.of(RsWaDefaultSecondFactorAuthenticator.NOTE_CURRENT_EXECUTION, WA), h.notes);
        assertEquals(List.of(), lines);
    }

    @Test
    void wrapperLayoutOfTheRealm() {
        // korporat.json: rs-wa-second-factor (REQUIRED) = {rs-wa-default-2fa p10, rs-wa-2fa p20}.
        Map<String, List<AuthenticationExecutionModel>> m = korporat();
        m.get(PARENT).remove(0);
        m.get(PARENT).get(0).setPriority(10);
        KcHarness h = harness(m, true);
        run(h);
        assertEquals(Map.of(RsWaDefaultSecondFactorAuthenticator.NOTE_CURRENT_EXECUTION, WA), h.notes);
        assertEquals(List.of(), lines);
    }

    @Test
    void noteKeyIsTheKeycloakConstant() {
        // AuthenticationProcessor.CURRENT_AUTHENTICATION_EXECUTION 26.8.2 (SRC-1673); makna diuji keycloak-check S1/S2.
        assertEquals("current.authentication.execution", RsWaDefaultSecondFactorAuthenticator.NOTE_CURRENT_EXECUTION);
    }

    @Test
    void actionNeverWritesTheNote() {
        KcHarness h = harness(korporat(), true);
        h.params.add("authenticationExecution", RC);
        new RsWaDefaultSecondFactorAuthenticator().action(h.ctx);
        assertTrue(h.ctxRec.called("success"));
        assertEquals(Map.of(), h.notes, "catatan hanya ditulis di authenticate()");
        assertFalse(h.ctxRec.called("getAuthenticationSession"), "action() tidak menyentuh sesi autentikasi");
    }

    @Test
    void userWithoutVerifiedPhoneGetsNoNote() {
        KcHarness h = harness(korporat(), false);
        h.attrs.put(WaUser.ATTR_PHONE_PENDING, Fixtures.PHONE);
        run(h);
        assertEquals(Map.of(), h.notes);
        assertEquals(List.of(), lines, "bukan salah susun: tanpa WARNING");
    }

    @Test
    void resetPendingGetsNoNote() {
        KcHarness h = harness(korporat(), true);
        h.attrs.put(WaUser.ATTR_RESET_PENDING, "niat-1");
        run(h);
        assertEquals(Map.of(), h.notes);
    }

    @Test
    void noUserGetsNoNote() {
        KcHarness h = harness(korporat(), true);
        h.user = null;
        run(h);
        assertEquals(Map.of(), h.notes);
    }

    @Test
    void interleavedExecutionIsRejected() {
        Map<String, List<AuthenticationExecutionModel>> m = korporat();
        m.get(PARENT).add(2, exec("eks-sela", PARENT, "auth-cookie", Requirement.REQUIRED, 17));
        assertLayoutRejected(m);
    }

    @Test
    void subflowBeforeSelfIsNotUsed() {
        Map<String, List<AuthenticationExecutionModel>> m = korporat();
        AuthenticationExecutionModel sub = m.get(PARENT).remove(2);
        m.get(PARENT).add(0, sub);
        assertLayoutRejected(m);
    }

    @Test
    void selfLastIsRejected() {
        Map<String, List<AuthenticationExecutionModel>> m = korporat();
        m.get(PARENT).remove(2);
        assertLayoutRejected(m);
    }

    @Test
    void nextSubflowMustBeRequired() {
        for (Requirement r : new Requirement[] {Requirement.ALTERNATIVE, Requirement.CONDITIONAL, Requirement.DISABLED}) {
            Map<String, List<AuthenticationExecutionModel>> m = korporat();
            m.get(PARENT).get(2).setRequirement(r);
            assertLayoutRejected(m);
        }
    }

    @Test
    void whatsAppChildMustBeAlternative() {
        for (Requirement r : new Requirement[] {Requirement.REQUIRED, Requirement.DISABLED, Requirement.CONDITIONAL}) {
            Map<String, List<AuthenticationExecutionModel>> m = korporat();
            m.get(SUB).get(0).setRequirement(r);
            assertLayoutRejected(m);
        }
    }

    @Test
    void exactlyOneWhatsAppChild() {
        Map<String, List<AuthenticationExecutionModel>> two = korporat();
        two.get(SUB).add(exec("eks-wa2", SUB, RsWaOtpFormAuthenticatorFactory.ID, Requirement.ALTERNATIVE, 30));
        assertLayoutRejected(two);
        Map<String, List<AuthenticationExecutionModel>> none = korporat();
        none.get(SUB).remove(0);
        assertLayoutRejected(none);
    }

    @Test
    void whatsAppOnlyAsDirectChild() {
        Map<String, List<AuthenticationExecutionModel>> m = korporat();
        AuthenticationExecutionModel wa = m.get(SUB).remove(0);
        m.get(SUB).add(0, flow("eks-dalam", SUB, "alur-dalam", Requirement.ALTERNATIVE, 10));
        wa.setParentFlow("alur-dalam");
        m.put("alur-dalam", new ArrayList<>(List.of(wa)));
        assertLayoutRejected(m);
    }

    @Test
    void nextExecutionThatIsNotAFlowIsRejected() {
        Map<String, List<AuthenticationExecutionModel>> m = korporat();
        m.get(PARENT).set(2, exec("eks-bukan-alur", PARENT, RsWaOtpFormAuthenticatorFactory.ID, Requirement.REQUIRED, 20));
        assertLayoutRejected(m);
    }

    /** Prioritas seri: urutan stream Keycloak (yang juga dipakai DefaultAuthenticationFlow) yang menentukan, bukan angka. */
    @Test
    void tiedPrioritiesFollowStreamOrder() {
        Map<String, List<AuthenticationExecutionModel>> m = korporat();
        m.get(PARENT).forEach(e -> e.setPriority(10));
        KcHarness h = harness(m, true);
        run(h);
        assertEquals(WA, h.notes.get(RsWaDefaultSecondFactorAuthenticator.NOTE_CURRENT_EXECUTION));

        Map<String, List<AuthenticationExecutionModel>> swapped = korporat();
        swapped.get(PARENT).forEach(e -> e.setPriority(10));
        AuthenticationExecutionModel sub = swapped.get(PARENT).remove(2);
        swapped.get(PARENT).add(1, sub);
        assertLayoutRejected(swapped);
    }

    @Test
    void selfMissingFromStreamIsRejected() {
        Map<String, List<AuthenticationExecutionModel>> m = korporat();
        KcHarness h = harness(m, true);
        AuthenticationExecutionModel lain = exec("eks-lain", PARENT, RsWaDefaultSecondFactorAuthenticatorFactory.ID, Requirement.REQUIRED, 15);
        h.ctxRec.on("getExecution", a -> lain);
        run(h);
        assertEquals(Map.of(), h.notes);
        assertEquals(List.of(RsWaDefaultSecondFactorAuthenticator.WARN_LAYOUT), lines);
    }

    @Test
    void nullInputsGiveNoTarget() {
        assertNull(RsWaDefaultSecondFactorAuthenticator.target(null, null));
        AuthenticationExecutionModel tanpaInduk = exec(SELF, null, RsWaDefaultSecondFactorAuthenticatorFactory.ID, Requirement.REQUIRED, 15);
        assertNull(RsWaDefaultSecondFactorAuthenticator.target(harness(korporat(), true).realm, tanpaInduk));
    }

    private void assertLayoutRejected(Map<String, List<AuthenticationExecutionModel>> m) {
        lines.clear();
        KcHarness h = harness(m, true);
        run(h);
        assertEquals(Map.of(), h.notes, "salah susun: tanpa catatan");
        assertEquals(List.of(RsWaDefaultSecondFactorAuthenticator.WARN_LAYOUT), lines, "satu WARNING konstan");
        for (String l : lines) {
            assertFalse(l.contains(Fixtures.PHONE) || l.contains(Fixtures.ACCOUNT) || l.contains(WA) || l.contains(SELF),
                    "WARNING tanpa data pengguna atau ID: " + l);
        }
    }

    // ------------------------------------------------------------------------------------------------ factory

    @Test
    void factoryIsRequiredOnlyUnconfigurableAndOutsideBruteForceCategories() {
        AuthenticatorFactory f = new RsWaDefaultSecondFactorAuthenticatorFactory();
        assertEquals("rs-wa-default-2fa", f.getId());
        assertArrayEquals(new Requirement[] {Requirement.REQUIRED}, f.getRequirementChoices());
        assertFalse(f.isUserSetupAllowed());
        assertFalse(f.isConfigurable());
        assertEquals(List.of(), f.getConfigProperties());
        assertNotNull(f.getReferenceCategory());
        assertFalse(Set.of("password", "otp", "recovery-authn-code").contains(f.getReferenceCategory()));
        RsWaDefaultSecondFactorAuthenticator a = assertInstanceOf(RsWaDefaultSecondFactorAuthenticator.class, f.create(null));
        assertTrue(a.requiresUser());
        assertTrue(a.configuredFor(null, null, null));
    }

    /** F1 (e) review TD-204: keempat factory autentikator dan rs-wa-enroll terdaftar lewat META-INF/services. */
    @Test
    void serviceLoaderRegistersAllFactories() {
        Set<String> auth = new TreeSet<>();
        for (AuthenticatorFactory f : ServiceLoader.load(AuthenticatorFactory.class)) {
            auth.add(f.getId());
        }
        assertEquals(new TreeSet<>(Set.of("rs-wa-otp-form", "rs-wa-gate", "rs-wa-account-guard", "rs-wa-default-2fa")), auth);
        Set<String> ra = new TreeSet<>();
        for (RequiredActionFactory f : ServiceLoader.load(RequiredActionFactory.class)) {
            ra.add(f.getId());
        }
        assertEquals(Set.of("rs-wa-enroll"), ra);
    }
}
