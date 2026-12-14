// A32-T6 (ADR-032 butir 2, KEPUTUSAN-836–850), diperluas CR-048 B48-T2/B48-T3 ke realm `pasien` (KEPUTUSAN-1340..1344;
// nama berkas dipertahankan karena dirujuk register): realm `korporat` sebagai kode wajib memuat faktor kedua kode WhatsApp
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
  enabled: boolean;
  browserFlow: string;
  resetCredentialsFlow: string;
  directGrantFlow: string;
  passwordPolicy: string;
  loginTheme?: string;
  emailTheme?: string;
  registrationAllowed?: boolean;
  ssoSessionIdleTimeout: number;
  ssoSessionMaxLifespan: number;
  ssoSessionMaxLifespanRememberMe?: number;
  attributes?: Record<string, string>;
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
  roles?: {
    realm?: { name: string; composite?: boolean; composites?: { realm?: string[]; client?: Record<string, string[]> } }[];
  };
  clientScopeMappings?: Record<string, { client: string; roles: string[] }[]>;
  userProfile: { attributes: Atribut[]; unmanagedAttributePolicy?: string };
}

const baca = (nama: string): Realm => JSON.parse(readFileSync(join(realms, `${nama}.json`), "utf8")) as Realm;
// CR-048 B48-T2/B48-T3 (KEPUTUSAN-1340, KEPUTUSAN-1344): realm aplikasi yang memakai kode WhatsApp. Struktur yang sama
// diuji per realm; yang berbeda hanya klien login pemuat mapper amr. `admin` belum beralih (TD-450) dan diuji tetap TOTP
// di akhir berkas. Daftar ini sama dengan keycloak_deploy_guard.REALM_WA, keycloak_check.REALM_WA, dan provider
// WaRealm.SERVED.
const REALM_WA = [
  { nama: "korporat", klienAmr: "rs-korporat-bff" },
  { nama: "pasien", klienAmr: "rs-pasien-mobile" },
  // B48-T4 (EN-17): realm nakes memakai kode WhatsApp sejak dibuat.
  { nama: "nakes", klienAmr: "rs-nakes-mobile" },
] as const;
const REALM_TOTP = ["admin"] as const;

const alur = (rj: Realm, alias: string): Alur | undefined => rj.authenticationFlows.find((f) => f.alias === alias);
const konfig = (rj: Realm, alias: string | undefined): Record<string, string> | undefined =>
  alias === undefined ? undefined : rj.authenticatorConfig.find((c) => c.alias === alias)?.config;

/** Pohon alur (rekursif) dalam bentuk ringkas yang dibandingkan persis: nama[REQUIREMENT]{konfig} dan anak. */
interface Simpul {
  nama: string;
  requirement: string;
  priority: number;
  konfig?: Record<string, string>;
  anak?: Simpul[];
}
function pohon(rj: Realm, alias: string): Simpul[] {
  const f = alur(rj, alias);
  if (f === undefined) return [];
  return [...f.authenticationExecutions]
    .sort((a, b) => a.priority - b.priority)
    .map((e) => {
      const s: Simpul = {
        nama: e.authenticatorFlow ? `alur:${e.flowAlias ?? "?"}` : (e.authenticator ?? "?"),
        requirement: e.requirement,
        priority: e.priority,
      };
      const k = konfig(rj, e.authenticatorConfig);
      if (k !== undefined) s.konfig = k;
      if (e.authenticatorFlow) s.anak = pohon(rj, e.flowAlias ?? "");
      return s;
    });
}

// Masa berlaku nilai amr (AmrUtils 26.8.2: authTime + maxAge >= sekarang; bawaan 0) harus mencakup sesi SSO terpanjang,
// termasuk "ingat perangkat", agar token hasil refresh dan SSO tetap memuat amr. Pasien: sesi panjang (KEPUTUSAN-895);
// lama sesi ditegaskan KEPUTUSAN-1348 (30/90 hari), satu tempat ubah = ssoSession* di pasien.json, dan test ini merah bila nilai
// referensi amr tidak lagi mencakupnya.
const maxAge = (rj: Realm): string => String(Math.max(rj.ssoSessionMaxLifespan, rj.ssoSessionMaxLifespanRememberMe ?? 0));
const ref = (rj: Realm, nilai: string, tambahan: Record<string, string> = {}): Record<string, string> => ({
  ...tambahan,
  "default.reference.value": nilai,
  "default.reference.maxAge": maxAge(rj),
});

const browser = (rj: Realm): Simpul[] => [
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
          { nama: "rs-wa-gate", requirement: "REQUIRED", priority: 10, konfig: ref(rj, "pwd") },
          {
            // TD-204 (KEPUTUSAN-872, KEPUTUSAN-876): pembungkus faktor kedua. rs-wa-default-2fa (tanpa konfigurasi, tanpa
            // nilai amr) anak pertama; bila factory-nya hilang saat impor, pembungkus REQUIRED kosong dan alur gagal.
            nama: "alur:rs-wa-second-factor",
            requirement: "REQUIRED",
            priority: 20,
            anak: [
              { nama: "rs-wa-default-2fa", requirement: "REQUIRED", priority: 10 },
              {
                nama: "alur:rs-wa-2fa",
                requirement: "REQUIRED",
                priority: 20,
                anak: [
                  { nama: "rs-wa-otp-form", requirement: "ALTERNATIVE", priority: 10, konfig: ref(rj, "wa_otp", { "rs-wa-purpose": "login" }) },
                  { nama: "auth-recovery-authn-code-form", requirement: "ALTERNATIVE", priority: 20, konfig: ref(rj, "rcode") },
                ],
              },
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
    nama: "alur:rs-wa-reset-second-factor",
    requirement: "REQUIRED",
    priority: 40,
    anak: [
      { nama: "rs-wa-default-2fa", requirement: "REQUIRED", priority: 10 },
      {
        nama: "alur:rs-wa-reset-2fa",
        requirement: "REQUIRED",
        priority: 20,
        anak: [
          { nama: "rs-wa-otp-form", requirement: "ALTERNATIVE", priority: 10, konfig: { "rs-wa-purpose": "reset" } },
          { nama: "auth-recovery-authn-code-form", requirement: "ALTERNATIVE", priority: 20 },
        ],
      },
    ],
  },
  { nama: "reset-password", requirement: "REQUIRED", priority: 50 },
];

// B4 ([USER] Telegram 2026-12-03 15:06 "A"): direct grant HR selalu ditolak, tanpa validasi pengguna.
const DIRECT_GRANT: Simpul[] = [{ nama: "deny-access-authenticator", requirement: "REQUIRED", priority: 10 }];

describe.each(REALM_WA)("realm $nama: faktor kedua kode WhatsApp (A32-T6, B48-T3, ADR-032 butir 2)", ({ nama, klienAmr }) => {
  const rj = baca(nama);
  it("alur terikat memakai alias tetap", () => {
    expect([rj.browserFlow, rj.resetCredentialsFlow, rj.directGrantFlow]).toEqual([
      "rs-browser-mfa",
      "rs-reset-credentials-mfa",
      "rs-direct-grant-mfa",
    ]);
  });

  it("alur browser persis: identifikasi (cookie | gerbang + kode WhatsApp/kode pemulihan) lalu penjaga sesi", () => {
    expect(pohon(rj, "rs-browser-mfa")).toEqual(browser(rj));
  });

  it("alur atur ulang persis: email, penjaga mode reset, kode WhatsApp/kode pemulihan, password baru", () => {
    expect(pohon(rj, "rs-reset-credentials-mfa")).toEqual(RESET);
  });

  it("alur direct grant hanya deny-access-authenticator (B4)", () => {
    expect(pohon(rj, "rs-direct-grant-mfa")).toEqual(DIRECT_GRANT);
  });

  it("hanya alur yang dirujuk yang ada (tanpa sisa alur TOTP)", () => {
    const dirujuk = new Set<string>();
    const kunjungi = (alias: string): void => {
      dirujuk.add(alias);
      for (const e of alur(rj, alias)?.authenticationExecutions ?? []) if (e.authenticatorFlow) kunjungi(e.flowAlias ?? "");
    };
    for (const a of [rj.browserFlow, rj.resetCredentialsFlow, rj.directGrantFlow]) kunjungi(a);
    expect(rj.authenticationFlows.map((f) => f.alias).sort()).toEqual([...dirujuk].sort());
    const konfigDipakai = new Set(
      rj.authenticationFlows.flatMap((f) => f.authenticationExecutions.map((e) => e.authenticatorConfig)),
    );
    expect(rj.authenticatorConfig.map((c) => c.alias).filter((a) => !konfigDipakai.has(a))).toEqual([]);
  });

  it("syarat (1)-(2): setiap subalur berisi rs-wa-otp-form didahului rs-wa-gate (reset: penjaga) di alur leluhurnya", () => {
    const berisiOtp = new Set(
      rj.authenticationFlows
        .filter((f) => f.authenticationExecutions.some((e) => e.authenticator === "rs-wa-otp-form"))
        .map((f) => f.alias),
    );
    expect([...berisiOtp].sort()).toEqual(["rs-wa-2fa", "rs-wa-reset-2fa"]);
    // Eksekusi REQUIRED yang berjalan sebelum subalur kode WhatsApp: saudara sebelumnya di setiap tingkat leluhur
    // (sejak TD-204 subalur itu berada di dalam pembungkus faktor kedua, KEPUTUSAN-876).
    const sebelumnya = new Map<string, string[]>();
    const telusuri = (alias: string, warisan: string[]): void => {
      const isi = [...(alur(rj, alias)?.authenticationExecutions ?? [])].sort((a, b) => a.priority - b.priority);
      isi.forEach((e, i) => {
        const dulu = [...warisan, ...isi.slice(0, i).filter((x) => x.requirement === "REQUIRED").map((x) => x.authenticator ?? `alur:${x.flowAlias ?? ""}`)];
        if (e.authenticatorFlow) {
          if (berisiOtp.has(e.flowAlias ?? "")) sebelumnya.set(e.flowAlias ?? "", dulu);
          telusuri(e.flowAlias ?? "", dulu);
        }
      });
    };
    telusuri(rj.browserFlow, []);
    telusuri(rj.resetCredentialsFlow, []);
    for (const f of rj.authenticationFlows) {
      expect(f.topLevel && berisiOtp.has(f.alias), `${f.alias}: rs-wa-otp-form tidak langsung di alur puncak`).toBe(false);
    }
    // Di alur reset tidak ada formulir password: penjaga mode reset sesudah langkah email menggantikan gerbang.
    expect(sebelumnya.get("rs-wa-2fa"), "rs-wa-gate REQUIRED sebelum subalur kode WhatsApp").toContain("rs-wa-gate");
    expect(sebelumnya.get("rs-wa-reset-2fa"), "rs-wa-account-guard REQUIRED sebelum subalur kode WhatsApp").toContain("rs-wa-account-guard");
    expect(sebelumnya.size, "setiap subalur kode WhatsApp dirujuk dan diperiksa").toBe(berisiOtp.size);
  });

  // TD-204 (KEPUTUSAN-872–876, F4 review): rs-wa-default-2fa tepat dua, masing-masing langsung diikuti subalur REQUIRED
  // dengan tepat satu anak langsung rs-wa-otp-form ALTERNATIVE; tanpa konfigurasi; tidak di alur direct grant.
  it("TD-204: rs-wa-default-2fa langsung sebelum subalur faktor kedua, tanpa konfigurasi", () => {
    const letak: string[] = [];
    for (const f of rj.authenticationFlows) {
      const isi = [...f.authenticationExecutions].sort((a, b) => a.priority - b.priority);
      isi.forEach((e, i) => {
        if (e.authenticator !== "rs-wa-default-2fa") return;
        letak.push(f.alias);
        expect(e.authenticatorConfig, `${f.alias}: tanpa konfigurasi (tanpa amr)`).toBeUndefined();
        expect(e.requirement).toBe("REQUIRED");
        const lanjut = isi[i + 1];
        expect(lanjut?.authenticatorFlow && lanjut.requirement === "REQUIRED", `${f.alias}: berikutnya subalur REQUIRED`).toBe(true);
        const anak = alur(rj, lanjut?.flowAlias ?? "")?.authenticationExecutions ?? [];
        const wa = anak.filter((x) => x.authenticator === "rs-wa-otp-form");
        expect(wa.length, `${f.alias}: tepat satu rs-wa-otp-form anak langsung`).toBe(1);
        expect(wa[0]?.requirement).toBe("ALTERNATIVE");
        expect(new Set(isi.map((x) => x.priority)).size, `${f.alias}: tanpa prioritas seri`).toBe(isi.length);
      });
    }
    expect(letak.sort()).toEqual(["rs-wa-reset-second-factor", "rs-wa-second-factor"]);
  });

  it("TD-204: alias dan deskripsi alur di semua realm muat kolom varchar(255) Keycloak (impor gagal 500 bila lebih)", () => {
    // Bukti: run keycloak-check TD-204 2026-12-04, PSQLException "value too long for type character varying(255)"
    // saat keycloak-config-cli membuat rs-reset-credentials-mfa dengan deskripsi 295 karakter (KEPUTUSAN-878).
    for (const berkas of readdirSync(realms).filter((f) => f.endsWith(".json"))) {
      const isi = JSON.parse(readFileSync(join(realms, berkas), "utf8")) as { authenticationFlows?: { alias: string; description?: string }[] };
      for (const f of isi.authenticationFlows ?? []) {
        expect([berkas, f.alias, Array.from(f.alias).length <= 255]).toEqual([berkas, f.alias, true]);
        expect([berkas, f.alias, Array.from(f.description ?? "").length <= 255]).toEqual([berkas, f.alias, true]);
      }
    }
  });

  // F1 (c) review TD-204 (KEPUTUSAN-876, SRC-1680): keycloak-config-cli 6.5.1 membuat ulang alur puncak yang berubah,
  // membuat eksekusi satu per satu menurut prioritas (diamati di log debug run V7c: rs-wa-gate p10 dibuat sebelum
  // rs-wa-default-2fa p15 walau larik menaruhnya di depan), berhenti di galat pertama, dan tetap mengikat alur sebagian.
  // Urutan larik tidak dapat dipakai sebagai pengaman; yang dipakai struktur: setiap autentikator provider rs-wa-* yang
  // baru adalah anak pertama subalur REQUIRED, sehingga factory yang hilang meninggalkan subalur REQUIRED kosong (alur
  // gagal). Test ini mensimulasikan impor terpotong di setiap autentikator provider rs-wa-* (urutan pembuatan = DFS
  // menurut prioritas) dan menilai apakah alur terikat sebagian dapat selesai TANPA faktor kedua (kode WhatsApp dan
  // kode pemulihan selalu gagal, cookie SSO tidak ada, eksekusi lain berhasil). Pengecualian yang diterima dicatat
  // eksplisit (TD-225); sisanya ditutup pra-impor (F1 a) dan pasca-impor (F1 b).
  it("F1 (c): impor terpotong di factory rs-wa-* mana pun tidak menghasilkan alur yang selesai tanpa faktor kedua", () => {
    const larikUrut = (alias: string): Eksekusi[] => alur(rj, alias)?.authenticationExecutions ?? [];
    for (const f of rj.authenticationFlows) {
      const p = larikUrut(f.alias).map((e) => e.priority);
      expect([f.alias, p], `${f.alias}: larik = urutan prioritas, tanpa seri`).toEqual([f.alias, [...new Set(p)].sort((x, y) => x - y)]);
    }
    const FAKTOR_KEDUA = new Set(["rs-wa-otp-form", "auth-recovery-authn-code-form"]);
    // Urutan pembuatan keycloak-config-cli: DFS, subalur dibuat lalu isinya, menurut prioritas.
    const urutanBuat = (alias: string): Eksekusi[] =>
      larikUrut(alias).flatMap((e) => (e.authenticatorFlow ? [e, ...urutanBuat(e.flowAlias ?? "")] : [e]));
    // Nilai alur terpotong: eksekusi yang belum dibuat dianggap tidak ada (subalur tanpa isi = gagal).
    const lolos = (alias: string, dibuat: Set<Eksekusi>): boolean => {
      const isi = larikUrut(alias).filter((e) => dibuat.has(e));
      const req = isi.filter((e) => e.requirement === "REQUIRED");
      const alt = isi.filter((e) => e.requirement === "ALTERNATIVE");
      const satu = (e: Eksekusi): boolean =>
        e.authenticatorFlow ? lolos(e.flowAlias ?? "", dibuat) : !FAKTOR_KEDUA.has(e.authenticator ?? "") && e.authenticator !== "auth-cookie";
      if (req.length > 0) return req.every(satu);
      return alt.some(satu);
    };
    const tidakAman: string[] = [];
    for (const puncak of [rj.browserFlow, rj.resetCredentialsFlow]) {
      const urut = urutanBuat(puncak);
      expect(lolos(puncak, new Set(urut)), `${puncak}: alur lengkap tidak selesai tanpa faktor kedua`).toBe(false);
      urut.forEach((e, i) => {
        if (e.authenticatorFlow || !(e.authenticator ?? "").startsWith("rs-wa-")) return;
        if (lolos(puncak, new Set(urut.slice(0, i)))) tidakAman.push(`${puncak}/${e.authenticator ?? ""}`);
      });
    }
    // TD-225: realm sejak A32-T6. Image tanpa factory penjaga membuat alur atur ulang berhenti sesudah langkah email.
    // Bukan bagian TD-204 (image yang berjalan sudah memuat penjaga); ditutup pasca-impor yang menutup realm.
    expect(tidakAman).toEqual(["rs-reset-credentials-mfa/rs-wa-account-guard"]);
  });

  // TD-226 (F1 review keamanan TD-204; KEPUTUSAN-881, KEPUTUSAN-885; SRC-1681). Struktur pembungkus di atas hanya
  // gagal-tertutup untuk factory yang HILANG. Galat sementara di langkah mana pun juga memotong impor:
  // - Keycloak 26.8.2 membuat subalur (addExecutionFlow) dengan requirement DISABLED;
  // - eksekusi di dalam subalur (addExecutionToFlow) juga dibuat DISABLED bila factory punya lebih dari satu pilihan
  //   requirement. Simulasi ini memakai DISABLED untuk semua, kasus terburuk;
  // - keycloak-config-cli menyetel requirement dengan PUT terpisah. Eksekusi langsung di alur puncak dibuat dengan
  //   requirement-nya.
  // Simulasi memotong di setiap langkah, termasuk "subalur sudah dibuat tetapi masih DISABLED", lalu membuktikan:
  // (1) struktur tidak menutup semua potongan: rs-wa-second-factor DISABLED berarti password saja;
  // (2) setiap potongan menghasilkan pohon yang berbeda dari berkas, sehingga pasca-impor tidak membuka realm;
  // (3) realm tertutup selama impor (`enabled: false` di berkas), sehingga potongan mana pun tidak pernah melayani login.
  it("F1 (c) TD-226: potongan di langkah mana pun (subalur masih DISABLED) ditutup realm tertutup sampai pasca-impor", () => {
    interface Langkah {
      e: Eksekusi;
      req: string;
    }
    const isiUrut = (alias: string): Eksekusi[] => [...(alur(rj, alias)?.authenticationExecutions ?? [])].sort((a, b) => a.priority - b.priority);
    const langkah = (alias: string, puncak: boolean): Langkah[] =>
      isiUrut(alias).flatMap((e): Langkah[] => {
        if (e.authenticatorFlow) return [{ e, req: "DISABLED" }, { e, req: e.requirement }, ...langkah(e.flowAlias ?? "", false)];
        return puncak ? [{ e, req: e.requirement }] : [{ e, req: "DISABLED" }, { e, req: e.requirement }];
      });
    const FAKTOR_KEDUA = new Set(["rs-wa-otp-form", "auth-recovery-authn-code-form"]);
    // Penilaian DefaultAuthenticationFlow 26.8.2 (SRC-1672): DISABLED dan yang belum dibuat diabaikan; ada REQUIRED = semua
    // REQUIRED harus berhasil; tanpa REQUIRED = salah satu ALTERNATIVE; subalur tanpa isi aktif tidak pernah berhasil.
    const lolos = (alias: string, req: Map<Eksekusi, string>): boolean => {
      const isi = isiUrut(alias).filter((e) => req.has(e));
      const satu = (e: Eksekusi): boolean =>
        e.authenticatorFlow ? lolos(e.flowAlias ?? "", req) : !FAKTOR_KEDUA.has(e.authenticator ?? "") && e.authenticator !== "auth-cookie";
      const wajib = isi.filter((e) => req.get(e) === "REQUIRED");
      if (wajib.length > 0) return wajib.every(satu);
      return isi.filter((e) => req.get(e) === "ALTERNATIVE").some(satu);
    };
    const susunan = (alias: string, req: Map<Eksekusi, string>): string =>
      isiUrut(alias)
        .filter((e) => req.has(e))
        .map((e) => `${e.authenticator ?? `alur:${e.flowAlias ?? ""}`}[${req.get(e) ?? ""}]${e.authenticatorFlow ? `(${susunan(e.flowAlias ?? "", req)})` : ""}`)
        .join(",");
    const tidakAman: string[] = [];
    for (const puncak of [rj.browserFlow, rj.resetCredentialsFlow]) {
      const urut = langkah(puncak, true);
      const keadaan = (n: number): Map<Eksekusi, string> => new Map(urut.slice(0, n).map((l) => [l.e, l.req] as const));
      const penuh = keadaan(urut.length);
      expect(lolos(puncak, penuh), `${puncak}: alur lengkap tidak selesai tanpa faktor kedua`).toBe(false);
      for (let n = 0; n < urut.length; n++) {
        const k = keadaan(n);
        // (2) pasca-impor membandingkan pohon persis: potongan apa pun berbeda dari berkas.
        expect(susunan(puncak, k) === susunan(puncak, penuh), `${puncak}: potongan ${String(n)} berbeda dari berkas`).toBe(false);
        const terakhir = urut[n - 1];
        if (terakhir !== undefined && lolos(puncak, k)) {
          tidakAman.push(`${puncak}/${terakhir.e.authenticator ?? `alur:${terakhir.e.flowAlias ?? ""}`}[${terakhir.req}]`);
        }
      }
    }
    // (1) Potongan yang disebut review: pembungkus faktor kedua sudah dibuat tetapi masih DISABLED = alur password saja.
    expect(tidakAman).toEqual(
      expect.arrayContaining([
        "rs-browser-mfa/alur:rs-wa-second-factor[DISABLED]",
        "rs-reset-credentials-mfa/alur:rs-wa-reset-second-factor[DISABLED]",
      ]),
    );
    // (3) Karena itu realm kode WhatsApp tertutup selama impor dan hanya dibuka pasca-impor yang lulus
    // (infra/keycloak/test/keycloak_deploy_guard.py; test unit test_keycloak_deploy_guard.py).
    expect(rj.enabled, "rj.json: realm tertutup selama impor (dibuka hanya oleh pasca-impor)").toBe(false);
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
    for (const f of rj.authenticationFlows)
      for (const e of f.authenticationExecutions) {
        expect(terlarang.has(e.authenticator ?? ""), `${f.alias}: ${e.authenticator ?? ""}`).toBe(false);
        expect(e.requirement, `${f.alias}: tanpa CONDITIONAL/OPTIONAL/DISABLED`).toMatch(/^(REQUIRED|ALTERNATIVE)$/);
        expect(e.userSetupAllowed ?? false).toBe(false);
      }
  });

  it("TD-192 K2: tanpa direct grant, implicit, device, CIBA, token exchange, atau override alur di klien mana pun", () => {
    for (const c of rj.clients) {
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
    expect(rj.identityProviders ?? []).toEqual([]);
    expect(rj.identityProviderMappers ?? []).toEqual([]);
    const teks = JSON.stringify({
      users: rj.users ?? [],
      roles: rj.roles ?? {},
      clientScopeMappings: rj.clientScopeMappings ?? {},
    });
    expect(teks).not.toContain("impersonation");
    expect(rj.clientScopeMappings).toEqual({
      "realm-management": [
        { client: "rs-backend-event-reader", roles: ["view-events"] },
        { client: "rs-backend-idp-worker", roles: ["manage-users"] },
      ],
    });
  });

  it("aksi wajib: CONFIGURE_TOTP mati, rs-wa-enroll sesudah UPDATE_PASSWORD, kode pemulihan sesudah rs-wa-enroll", () => {
    const ra = new Map(rj.requiredActions.map((a) => [a.alias, a]));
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
    const prio = rj.requiredActions.map((a) => a.priority);
    expect(new Set(prio).size, "prioritas unik").toBe(prio.length);
  });

  it("R6: kc_action UPDATE_PASSWORD dan CONFIGURE_RECOVERY_AUTHN_CODES selalu memaksa autentikasi ulang", () => {
    expect(rj.passwordPolicy).toContain("maxAuthAge(0)");
    expect(rj.passwordPolicy).not.toContain("forceExpiredPasswordChange");
    const rc = rj.requiredActions.find((a) => a.alias === "CONFIGURE_RECOVERY_AUTHN_CODES");
    expect(rc?.config).toEqual({ max_auth_age: "0", warning_threshold: "4" });
  });

  it("realm: passkeys mati, detail representasi admin event mati, maxTemporaryLockouts 0 (TD-157)", () => {
    expect(rj.webAuthnPolicyPasswordlessPasskeysEnabled ?? false).toBe(false);
    expect(rj.adminEventsDetailsEnabled).toBe(false);
    expect(rj.maxTemporaryLockouts).toBe(0);
  });

  it("profil pengguna: atribut rs_wa_* hanya admin, tervalidasi, tanpa wajib isi; atribut tak terkelola tidak diizinkan", () => {
    const at = new Map(rj.userProfile.attributes.map((a) => [a.name, a]));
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
    expect(rj.userProfile.unmanagedAttributePolicy).toBeUndefined();
  });

  it("klien login: mapper amr hanya di access token; nilai referensi eksekusi mencakup sesi SSO terpanjang", () => {
    const bff = rj.clients.find((c) => c.clientId === klienAmr);
    const amr = (bff?.protocolMappers ?? []).filter((m) => m.protocolMapper === "oidc-amr-mapper");
    expect(amr).toHaveLength(1);
    expect(amr[0]?.config).toEqual({
      "access.token.claim": "true",
      "id.token.claim": "false",
      "introspection.token.claim": "false",
      "lightweight.claim": "false",
    });
    const refs = rj.authenticatorConfig.filter((c) => "default.reference.value" in c.config);
    expect(refs.map((c) => c.config["default.reference.value"]).sort()).toEqual(["pwd", "rcode", "wa_otp"]);
    for (const c of refs) expect(Number(c.config["default.reference.maxAge"])).toBeGreaterThanOrEqual(Number(maxAge(rj)));
  });

  // A32-T14 B7a (rancangan §2.6 butir 2, KEPUTUSAN-1197, review keamanan S-5): token offline tidak terpengaruh logout
  // admin (rancangan A32-T14 §2.5), jadi tidak ada pengguna HR yang boleh memegang peran offline_access (syarat penerbitan token offline,
  // UserSessionManager.isOfflineTokenAllowed, SRC-1890). Bukti hidup (impor realm benar-benar tanpa offline_access di
  // peran bawaan, permintaan scope offline_access tidak menerbitkan token offline): keycloak_check.py cek_reset_wa_pekerja.
  it("peran bawaan realm tanpa offline_access; tidak ada pemetaan peran yang memberikannya", () => {
    const bawaan = rj.roles?.realm?.find((x) => x.name === `default-roles-${nama}`);
    expect(bawaan?.composite).toBe(true);
    expect(bawaan?.composites?.realm ?? []).not.toContain("offline_access");
    const teks = JSON.stringify({ users: rj.users ?? [], scope: rj.clientScopeMappings ?? {} });
    expect(teks).not.toContain("offline_access");
  });
});

// CR-048 B48-T2 (KEPUTUSAN-1340, dibalik dari ADR-032 butir 9 lama "realm lain tidak merujuk provider"): setiap realm
// aplikasi merujuk rs-wa-otp-form dan tanpa TOTP, kecuali realm yang secara eksplisit belum beralih (admin, TD-450).
// Realm baru wajib masuk salah satu daftar, sehingga realm yang lupa dikonversi merah di sini.
describe("semua realm aplikasi: kode WhatsApp, tanpa TOTP (B48-T2)", () => {
  const berkas = readdirSync(realms)
    .filter((f) => f.endsWith(".json"))
    .map((f) => f.slice(0, -".json".length))
    .sort();

  it("setiap berkas realm terdaftar sebagai realm kode WhatsApp atau realm TOTP yang belum beralih", () => {
    expect(berkas).toEqual([...REALM_WA.map((x) => x.nama), ...REALM_TOTP].sort());
  });

  it.each(REALM_WA)("$nama merujuk rs-wa-otp-form dan rs-wa-enroll, tanpa autentikator atau aksi TOTP", ({ nama }) => {
    const rj = baca(nama);
    const auth = rj.authenticationFlows.flatMap((f) => f.authenticationExecutions.map((e) => e.authenticator ?? ""));
    expect(auth).toContain("rs-wa-otp-form");
    expect(auth.filter((a) => a.includes("otp") && a !== "rs-wa-otp-form")).toEqual([]);
    const ra = new Map(rj.requiredActions.map((a) => [a.alias, a]));
    expect(ra.get("rs-wa-enroll")?.enabled).toBe(true);
    expect(ra.get("CONFIGURE_TOTP")?.enabled ?? false).toBe(false);
  });

  it.each(REALM_TOTP)("%s belum beralih (TD-450): tidak merujuk provider rs-wa-* dan tetap TOTP", (nama) => {
    expect(readFileSync(join(realms, `${nama}.json`), "utf8")).not.toMatch(/rs-wa-/);
    const rj = baca(nama);
    expect(rj.requiredActions.find((a) => a.alias === "CONFIGURE_TOTP")?.enabled).toBe(true);
    expect(rj.authenticationFlows.some((f) => f.authenticationExecutions.some((e) => e.authenticator === "auth-otp-form"))).toBe(true);
  });
});

// CR-048 B48-T2/B48-T3: konfigurasi per realm dan keputusan khusus pasien.
describe("konfigurasi per realm kode WhatsApp (B48-T2, B48-T3)", () => {
  it("mode kode pemulihan eksplisit per realm: opsional untuk HR dan pasien, wajib untuk tenaga kesehatan (Q48-2 B, KEPUTUSAN-664)", () => {
    const harap: Record<string, string> = { korporat: "optional", pasien: "optional", nakes: "required" };
    for (const { nama } of REALM_WA) {
      expect(baca(nama).attributes?.["rs-wa-recovery-codes"], nama).toBe(harap[nama]);
    }
    // Mode wajib butuh aksi bawaan kode pemulihan aktif (WaRealm.RecoveryCodes: aksi mati pada mode wajib = salah konfigurasi).
    expect(baca("nakes").requiredActions.find((a) => a.alias === "CONFIGURE_RECOVERY_AUTHN_CODES")?.enabled).toBe(true);
  });

  it("nakes: sesi 7 hari idle / 30 hari mutlak (ADR-011 butir 7 \"Tenaga kesehatan mobile\"), tema login sama dengan pasien (wireframe B01)", () => {
    const nakes = baca("nakes");
    expect([nakes.ssoSessionIdleTimeout, nakes.ssoSessionMaxLifespan]).toEqual([604800, 2592000]);
    expect([nakes.loginTheme, nakes.emailTheme]).toEqual(["ruang-sehat-pasien", "ruang-sehat-pasien"]);
    expect(nakes.passwordPolicy).toBe(baca("pasien").passwordPolicy);
    expect(nakes.registrationAllowed).toBe(false);
  });

  it("pasien: delete_credential mati (TD-113, KEPUTUSAN-656), maxAuthAge(0) tetap (F1-T76, KEPUTUSAN-655)", () => {
    const pasien = baca("pasien");
    expect(pasien.requiredActions.find((a) => a.alias === "delete_credential")?.enabled).toBe(false);
    expect(pasien.passwordPolicy).toContain("maxAuthAge(0)");
  });

  it("pasien: sesi 30 hari idle / 90 hari mutlak, tanpa kunci aplikasi (ADR-011 butir 7, KEPUTUSAN-1348)", () => {
    const pasien = baca("pasien");
    expect([pasien.ssoSessionIdleTimeout, pasien.ssoSessionMaxLifespan]).toEqual([2592000, 7776000]);
  });
});
