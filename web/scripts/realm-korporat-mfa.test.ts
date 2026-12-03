// A32-T6 (ADR-032 butir 2, KEPUTUSAN-836–850): realm `korporat` sebagai kode wajib memuat faktor kedua kode WhatsApp
// persis seperti rancangan. Penjaga statis ini berjalan di verify tanpa Docker; pemeriksaan hidup (drift isi eksekusi,
// perilaku) ada di infra/keycloak/test/keycloak_check.py. Dasar:
// - syarat masuk A32-T6 (1)-(2): setiap rs-wa-otp-form didahului rs-wa-gate di subalur yang sama;
// - TD-192 K2: tanpa direct grant, implicit, device/CIBA, token exchange, override alur, IdP, atau impersonation,
//   karena login pertama yang berhasil di realm ini mengaktifkan akun HR (KEPUTUSAN-829);
// - TD-182 dan R4 review rancangan: requirement setiap eksekusi dikunci (eksekusi REQUIRED dengan pengaturan pengguna
//   dihitung sukses oleh DefaultAuthenticationFlow 26.8.2), penjaga akun sesudah identifikasi dan sesudah langkah email;
// - R6: kc_action UPDATE_PASSWORD dan CONFIGURE_RECOVERY_AUTHN_CODES selalu memaksa autentikasi ulang.
import { readFileSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const realms = join(root, "infra", "keycloak", "realms");

interface Eksekusi {
  authenticator?: string;
  flowAlias?: string;
  authenticatorConfig?: string;
  requirement: string;
  priority: number;
  authenticatorFlow: boolean;
  userSetupAllowed?: boolean;
}
interface Alur {
  alias: string;
  topLevel: boolean;
  providerId: string;
  authenticationExecutions: Eksekusi[];
}
interface AksiWajib {
  alias: string;
  providerId: string;
  enabled: boolean;
  priority: number;
  config?: Record<string, string>;
}
interface Atribut {
  name: string;
  required?: unknown;
  validations?: Record<string, Record<string, unknown>>;
  permissions?: { view?: string[]; edit?: string[] };
  annotations?: unknown;
  group?: string;
}
interface Mapper {
  name: string;
  protocolMapper: string;
  config: Record<string, string>;
}
interface Klien {
  clientId: string;
  directAccessGrantsEnabled?: boolean;
  implicitFlowEnabled?: boolean;
  serviceAccountsEnabled?: boolean;
  authenticationFlowBindingOverrides?: Record<string, string>;
  attributes?: Record<string, string>;
  protocolMappers?: Mapper[];
}
interface Realm {
  browserFlow: string;
  resetCredentialsFlow: string;
  directGrantFlow: string;
  passwordPolicy: string;
  ssoSessionMaxLifespan: number;
  ssoSessionMaxLifespanRememberMe: number;
  adminEventsDetailsEnabled: boolean;
  maxTemporaryLockouts: number;
  webAuthnPolicyPasswordlessPasskeysEnabled?: boolean;
  authenticationFlows: Alur[];
  authenticatorConfig: { alias: string; config: Record<string, string> }[];
  requiredActions: AksiWajib[];
  clients: Klien[];
  identityProviders?: unknown[];
  identityProviderMappers?: unknown[];
  users?: { username?: string; clientRoles?: Record<string, string[]>; realmRoles?: string[] }[];
  roles?: { realm?: { name: string; composite?: boolean; composites?: { client?: Record<string, string[]> } }[] };
  clientScopeMappings?: Record<string, { client: string; roles: string[] }[]>;
  userProfile: { attributes: Atribut[]; unmanagedAttributePolicy?: string };
}

const baca = (nama: string): Realm => JSON.parse(readFileSync(join(realms, `${nama}.json`), "utf8")) as Realm;
const korporat = baca("korporat");

const alur = (alias: string): Alur | undefined => korporat.authenticationFlows.find((f) => f.alias === alias);
const konfig = (alias: string | undefined): Record<string, string> | undefined =>
  alias === undefined ? undefined : korporat.authenticatorConfig.find((c) => c.alias === alias)?.config;

/** Pohon alur (rekursif) dalam bentuk ringkas yang dibandingkan persis: nama[REQUIREMENT]{konfig} dan anak. */
interface Simpul {
  nama: string;
  requirement: string;
  priority: number;
  konfig?: Record<string, string>;
  anak?: Simpul[];
}
function pohon(alias: string): Simpul[] {
  const f = alur(alias);
  if (f === undefined) return [];
  return [...f.authenticationExecutions]
    .sort((a, b) => a.priority - b.priority)
    .map((e) => {
      const s: Simpul = {
        nama: e.authenticatorFlow ? `alur:${e.flowAlias ?? "?"}` : (e.authenticator ?? "?"),
        requirement: e.requirement,
        priority: e.priority,
      };
      const k = konfig(e.authenticatorConfig);
      if (k !== undefined) s.konfig = k;
      if (e.authenticatorFlow) s.anak = pohon(e.flowAlias ?? "");
      return s;
    });
}

// Masa berlaku nilai amr (AmrUtils 26.8.2: authTime + maxAge >= sekarang; bawaan 0) harus mencakup sesi SSO terpanjang,
// termasuk "ingat perangkat", agar token hasil refresh dan SSO tetap memuat amr.
const MAX_AGE = String(Math.max(korporat.ssoSessionMaxLifespan, korporat.ssoSessionMaxLifespanRememberMe));
const ref = (nilai: string, tambahan: Record<string, string> = {}): Record<string, string> => ({
  ...tambahan,
  "default.reference.value": nilai,
  "default.reference.maxAge": MAX_AGE,
});

const BROWSER: Simpul[] = [
  {
    nama: "alur:rs-wa-identify",
    requirement: "REQUIRED",
    priority: 10,
    anak: [
      { nama: "auth-cookie", requirement: "ALTERNATIVE", priority: 10 },
      {
        nama: "alur:rs-wa-forms",
        requirement: "ALTERNATIVE",
        priority: 20,
        anak: [
          { nama: "rs-wa-gate", requirement: "REQUIRED", priority: 10, konfig: ref("pwd") },
          {
            nama: "alur:rs-wa-2fa",
            requirement: "REQUIRED",
            priority: 20,
            anak: [
              { nama: "rs-wa-otp-form", requirement: "ALTERNATIVE", priority: 10, konfig: ref("wa_otp", { "rs-wa-purpose": "login" }) },
              { nama: "auth-recovery-authn-code-form", requirement: "ALTERNATIVE", priority: 20, konfig: ref("rcode") },
            ],
          },
        ],
      },
    ],
  },
  // B7 ([USER] Telegram 2026-12-03 15:09 "A"): satu autentikator penjaga akun sesudah identifikasi.
  { nama: "rs-wa-account-guard", requirement: "REQUIRED", priority: 20, konfig: { "rs-wa-guard-mode": "session" } },
];

const RESET: Simpul[] = [
  { nama: "reset-credentials-choose-user", requirement: "REQUIRED", priority: 10 },
  { nama: "reset-credential-email", requirement: "REQUIRED", priority: 20, konfig: { "force-login": "true" } },
  { nama: "rs-wa-account-guard", requirement: "REQUIRED", priority: 30, konfig: { "rs-wa-guard-mode": "reset" } },
  {
    nama: "alur:rs-wa-reset-2fa",
    requirement: "REQUIRED",
    priority: 40,
    anak: [
      { nama: "rs-wa-otp-form", requirement: "ALTERNATIVE", priority: 10, konfig: { "rs-wa-purpose": "reset" } },
      { nama: "auth-recovery-authn-code-form", requirement: "ALTERNATIVE", priority: 20 },
    ],
  },
  { nama: "reset-password", requirement: "REQUIRED", priority: 50 },
];

// B4 ([USER] Telegram 2026-12-03 15:06 "A"): direct grant HR selalu ditolak, tanpa validasi pengguna.
const DIRECT_GRANT: Simpul[] = [{ nama: "deny-access-authenticator", requirement: "REQUIRED", priority: 10 }];

describe("realm korporat: faktor kedua kode WhatsApp (A32-T6, ADR-032 butir 2)", () => {
  it("alur terikat memakai alias tetap", () => {
    expect([korporat.browserFlow, korporat.resetCredentialsFlow, korporat.directGrantFlow]).toEqual([
      "rs-browser-mfa",
      "rs-reset-credentials-mfa",
      "rs-direct-grant-mfa",
    ]);
  });

  it("alur browser persis: identifikasi (cookie | gerbang + kode WhatsApp/kode pemulihan) lalu penjaga sesi", () => {
    expect(pohon("rs-browser-mfa")).toEqual(BROWSER);
  });

  it("alur atur ulang persis: email, penjaga mode reset, kode WhatsApp/kode pemulihan, password baru", () => {
    expect(pohon("rs-reset-credentials-mfa")).toEqual(RESET);
  });

  it("alur direct grant hanya deny-access-authenticator (B4)", () => {
    expect(pohon("rs-direct-grant-mfa")).toEqual(DIRECT_GRANT);
  });

  it("hanya alur yang dirujuk yang ada (tanpa sisa alur TOTP)", () => {
    const dirujuk = new Set<string>();
    const kunjungi = (alias: string): void => {
      dirujuk.add(alias);
      for (const e of alur(alias)?.authenticationExecutions ?? []) if (e.authenticatorFlow) kunjungi(e.flowAlias ?? "");
    };
    for (const a of [korporat.browserFlow, korporat.resetCredentialsFlow, korporat.directGrantFlow]) kunjungi(a);
    expect(korporat.authenticationFlows.map((f) => f.alias).sort()).toEqual([...dirujuk].sort());
    const konfigDipakai = new Set(
      korporat.authenticationFlows.flatMap((f) => f.authenticationExecutions.map((e) => e.authenticatorConfig)),
    );
    expect(korporat.authenticatorConfig.map((c) => c.alias).filter((a) => !konfigDipakai.has(a))).toEqual([]);
  });

  it("syarat (1)-(2): setiap subalur berisi rs-wa-otp-form didahului rs-wa-gate (reset: penjaga) di alur induknya", () => {
    const berisiOtp = new Set(
      korporat.authenticationFlows
        .filter((f) => f.authenticationExecutions.some((e) => e.authenticator === "rs-wa-otp-form"))
        .map((f) => f.alias),
    );
    expect([...berisiOtp].sort()).toEqual(["rs-wa-2fa", "rs-wa-reset-2fa"]);
    let diperiksa = 0;
    for (const f of korporat.authenticationFlows) {
      expect(f.topLevel && berisiOtp.has(f.alias), `${f.alias}: rs-wa-otp-form tidak langsung di alur puncak`).toBe(false);
      const isi = [...f.authenticationExecutions].sort((a, b) => a.priority - b.priority);
      isi.forEach((e, i) => {
        if (!e.authenticatorFlow || !berisiOtp.has(e.flowAlias ?? "")) return;
        diperiksa += 1;
        const sebelum = isi.slice(0, i).filter((x) => x.requirement === "REQUIRED").map((x) => x.authenticator);
        // Di alur reset tidak ada formulir password: penjaga mode reset sesudah langkah email menggantikan gerbang.
        const pengganti = f.alias === "rs-reset-credentials-mfa" ? "rs-wa-account-guard" : "rs-wa-gate";
        expect(sebelum, `${f.alias}: ${pengganti} REQUIRED sebelum subalur kode WhatsApp`).toContain(pengganti);
      });
    }
    expect(diperiksa, "setiap subalur kode WhatsApp dirujuk dan diperiksa").toBe(berisiOtp.size);
  });

  it("tanpa autentikator TOTP, formulir password bawaan, IdP, atau kondisi yang dapat melewati faktor kedua", () => {
    const terlarang = new Set([
      "auth-username-password-form",
      "auth-otp-form",
      "direct-grant-validate-otp",
      "direct-grant-validate-password",
      "identity-provider-redirector",
      "conditional-user-configured",
      "conditional-sub-flow-executed",
      "auth-spnego",
      "webauthn-authenticator-passwordless",
    ]);
    for (const f of korporat.authenticationFlows)
      for (const e of f.authenticationExecutions) {
        expect(terlarang.has(e.authenticator ?? ""), `${f.alias}: ${e.authenticator ?? ""}`).toBe(false);
        expect(e.requirement, `${f.alias}: tanpa CONDITIONAL/OPTIONAL/DISABLED`).toMatch(/^(REQUIRED|ALTERNATIVE)$/);
        expect(e.userSetupAllowed ?? false).toBe(false);
      }
  });

  it("TD-192 K2: tanpa direct grant, implicit, device, CIBA, token exchange, atau override alur di klien mana pun", () => {
    for (const c of korporat.clients) {
      const at = c.attributes ?? {};
      // Tidak ditulis = false (ClientRepresentation tanpa nilai; klien bawaan account-console).
      expect(c.directAccessGrantsEnabled ?? false, `${c.clientId}: directAccessGrantsEnabled`).toBe(false);
      expect(c.implicitFlowEnabled ?? false, `${c.clientId}: implicit`).toBe(false);
      expect(at["oauth2.device.authorization.grant.enabled"] ?? "false", `${c.clientId}: device`).toBe("false");
      expect(at["oidc.ciba.grant.enabled"] ?? "false", `${c.clientId}: CIBA`).toBe("false");
      expect(at["standard.token.exchange.enabled"] ?? "false", `${c.clientId}: token exchange`).toBe("false");
      expect(c.authenticationFlowBindingOverrides ?? {}, `${c.clientId}: override alur`).toEqual({});
    }
  });

  it("TD-192 K2: tanpa identity provider dan tanpa pemberian peran impersonation", () => {
    expect(korporat.identityProviders ?? []).toEqual([]);
    expect(korporat.identityProviderMappers ?? []).toEqual([]);
    const teks = JSON.stringify({
      users: korporat.users ?? [],
      roles: korporat.roles ?? {},
      clientScopeMappings: korporat.clientScopeMappings ?? {},
    });
    expect(teks).not.toContain("impersonation");
    expect(korporat.clientScopeMappings).toEqual({
      "realm-management": [
        { client: "rs-backend-event-reader", roles: ["view-events"] },
        { client: "rs-backend-idp-worker", roles: ["manage-users"] },
      ],
    });
  });

  it("aksi wajib: CONFIGURE_TOTP mati, rs-wa-enroll sesudah UPDATE_PASSWORD, kode pemulihan sesudah rs-wa-enroll", () => {
    const ra = new Map(korporat.requiredActions.map((a) => [a.alias, a]));
    expect(ra.get("CONFIGURE_TOTP")?.enabled).toBe(false);
    const enroll = ra.get("rs-wa-enroll");
    expect(enroll?.providerId).toBe("rs-wa-enroll");
    expect(enroll?.enabled).toBe(true);
    const p = (a: string): number => ra.get(a)?.priority ?? Number.NaN;
    expect(ra.get("UPDATE_PASSWORD")?.enabled).toBe(true);
    expect(ra.get("CONFIGURE_RECOVERY_AUTHN_CODES")?.enabled).toBe(true);
    expect(p("VERIFY_EMAIL")).toBeLessThan(p("UPDATE_PASSWORD"));
    expect(p("UPDATE_PASSWORD")).toBeLessThan(p("rs-wa-enroll"));
    expect(p("rs-wa-enroll")).toBeLessThan(p("CONFIGURE_RECOVERY_AUTHN_CODES"));
    const prio = korporat.requiredActions.map((a) => a.priority);
    expect(new Set(prio).size, "prioritas unik").toBe(prio.length);
  });

  it("R6: kc_action UPDATE_PASSWORD dan CONFIGURE_RECOVERY_AUTHN_CODES selalu memaksa autentikasi ulang", () => {
    expect(korporat.passwordPolicy).toContain("maxAuthAge(0)");
    expect(korporat.passwordPolicy).not.toContain("forceExpiredPasswordChange");
    const rc = korporat.requiredActions.find((a) => a.alias === "CONFIGURE_RECOVERY_AUTHN_CODES");
    expect(rc?.config).toEqual({ max_auth_age: "0", warning_threshold: "4" });
  });

  it("realm: passkeys mati, detail representasi admin event mati, maxTemporaryLockouts 0 (TD-157)", () => {
    expect(korporat.webAuthnPolicyPasswordlessPasskeysEnabled ?? false).toBe(false);
    expect(korporat.adminEventsDetailsEnabled).toBe(false);
    expect(korporat.maxTemporaryLockouts).toBe(0);
  });

  it("profil pengguna: atribut rs_wa_* hanya admin, tervalidasi, tanpa wajib isi; atribut tak terkelola tidak diizinkan", () => {
    const at = new Map(korporat.userProfile.attributes.map((a) => [a.name, a]));
    const telp = "^\\+62[1-9][0-9]{7,12}$";
    const harap: Record<string, { pola: string; edit: string[] }> = {
      rs_wa_phone: { pola: telp, edit: ["admin"] },
      rs_wa_phone_pending: { pola: telp, edit: ["admin"] },
      rs_wa_reset_pending: { pola: "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$", edit: ["admin"] },
      rs_wa_recovery_bound_at: {
        pola: "^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\\.[0-9]{1,9})?Z$",
        edit: [],
      },
    };
    for (const [nama, h] of Object.entries(harap)) {
      const a = at.get(nama);
      expect(a, nama).toBeDefined();
      expect(a?.permissions).toEqual({ view: ["admin"], edit: h.edit });
      expect(a?.validations?.["pattern"]?.["pattern"], nama).toBe(h.pola);
      expect(a?.required, nama).toBeUndefined();
    }
    expect(korporat.userProfile.unmanagedAttributePolicy).toBeUndefined();
  });

  it("klien BFF: mapper amr hanya di access token; nilai referensi eksekusi mencakup sesi SSO terpanjang", () => {
    const bff = korporat.clients.find((c) => c.clientId === "rs-korporat-bff");
    const amr = (bff?.protocolMappers ?? []).filter((m) => m.protocolMapper === "oidc-amr-mapper");
    expect(amr).toHaveLength(1);
    expect(amr[0]?.config).toEqual({
      "access.token.claim": "true",
      "id.token.claim": "false",
      "introspection.token.claim": "false",
      "lightweight.claim": "false",
    });
    const refs = korporat.authenticatorConfig.filter((c) => "default.reference.value" in c.config);
    expect(refs.map((c) => c.config["default.reference.value"]).sort()).toEqual(["pwd", "rcode", "wa_otp"]);
    for (const c of refs) expect(Number(c.config["default.reference.maxAge"])).toBeGreaterThanOrEqual(Number(MAX_AGE));
  });

  it("realm lain tidak merujuk provider rs-wa-* dan tetap memakai TOTP (ADR-032 butir 9)", () => {
    const lain = readdirSync(realms)
      .filter((f) => f.endsWith(".json") && f !== "korporat.json")
      .map((f) => f.slice(0, -".json".length));
    expect(lain.length).toBeGreaterThan(0);
    for (const nama of lain) {
      const teks = readFileSync(join(realms, `${nama}.json`), "utf8");
      expect(teks, nama).not.toMatch(/rs-wa-/);
      const r = baca(nama);
      expect(r.requiredActions.find((a) => a.alias === "CONFIGURE_TOTP")?.enabled, nama).toBe(true);
      expect(r.authenticationFlows.some((f) => f.authenticationExecutions.some((e) => e.authenticator === "auth-otp-form")), nama).toBe(true);
    }
  });
});
