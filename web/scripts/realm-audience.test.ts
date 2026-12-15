// CR-028, TD-176: realm-as-code harus memuat audience mapper untuk setiap klien login yang memanggil API backend,
// kalau tidak API menolak tokennya dengan `wrong_audience` (401 rc 2001; ADR-011 butir 8). Nilai audiens wajib sama
// dengan AUTH_*_AUDIENCE di `.env.example` (dibaca rs-backend, apps/rs-backend/src/config.rs). Pemeriksaan hidup
// terhadap Keycloak (konfigurasi dan klaim `aud` token hasil Authorization Code + PKCE) ada di
// infra/keycloak/test/keycloak_check.py.
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const realms = join(root, "infra", "keycloak", "realms");

interface Mapper {
  name: string;
  protocolMapper: string;
  config: Record<string, string>;
}
interface Klien {
  clientId: string;
  standardFlowEnabled?: boolean;
  protocolMappers?: Mapper[];
}

// Klien bawaan Keycloak yang hanya ditimpa sebagian di realm-as-code (tidak dipakai login aplikasi).
const BAWAAN = new Set(["account", "account-console", "admin-cli", "broker", "realm-management", "security-admin-console"]);

// Setiap klien login (Authorization Code) di setiap realm wajib terdaftar di sini: audiens API backend-nya
// (nama variabel lingkungan rs-backend), atau pengecualian beralasan. Klien atau realm baru yang belum
// digolongkan menggagalkan test, sehingga klien yang lupa diberi audience tidak lolos diam-diam.
type Aturan = { audiensEnv: string } | { pengecualian: string };
const KLIEN_LOGIN: Record<string, Record<string, Aturan>> = {
  pasien: { "rs-pasien-mobile": { audiensEnv: "AUTH_PATIENT_AUDIENCE" } },
  admin: {
    "rs-backoffice-bff": { audiensEnv: "AUTH_ADMIN_AUDIENCE" },
    // TD-186: web/portal belum memanggil API backend; audiens API portal ditetapkan saat BFF portal tersambung.
    "rs-portal-bff": { pengecualian: "TD-186" },
  },
  korporat: { "rs-korporat-bff": { audiensEnv: "AUTH_CORPORATE_AUDIENCE" } },
  // EN-17: aplikasi tenaga kesehatan (Flutter, klien publik).
  nakes: { "rs-nakes-mobile": { audiensEnv: "AUTH_HEALTH_WORKER_AUDIENCE" } },
};

// Mapper non-audience yang diizinkan per klien login; selain ini menggagalkan test (KEPUTUSAN A32-T6).
// amr: realm kode WhatsApp (A32-T6 korporat; CR-048 B48-T3 pasien), diuji realm-korporat-mfa.test.ts.
const MAPPER_TAMBAHAN: Record<string, string[]> = {
  "korporat/rs-korporat-bff": ["oidc-amr-mapper"],
  "pasien/rs-pasien-mobile": ["oidc-amr-mapper"],
  "nakes/rs-nakes-mobile": ["oidc-amr-mapper"],
};

function envContoh(): Record<string, string> {
  const hasil: Record<string, string> = {};
  for (const baris of readFileSync(join(root, ".env.example"), "utf8").split("\n")) {
    const m = /^([A-Z0-9_]+)=(.*)$/.exec(baris.trim());
    if (m?.[1] !== undefined && m[2] !== undefined) hasil[m[1]] = m[2];
  }
  return hasil;
}

function klien(realm: string): Klien[] {
  return (JSON.parse(readFileSync(join(realms, `${realm}.json`), "utf8")) as { clients: Klien[] }).clients;
}

const berkasRealm = readdirSync(realms)
  .filter((f) => f.endsWith(".json"))
  .map((f) => f.slice(0, -".json".length))
  .sort();

describe("audience mapper klien login di realm-as-code (CR-028, TD-176)", () => {
  it("setiap realm di infra/keycloak/realms tergolong", () => {
    expect(berkasRealm).toEqual(Object.keys(KLIEN_LOGIN).sort());
  });

  for (const realm of berkasRealm) {
    it(`[${realm}] setiap klien login (standardFlowEnabled) tergolong: audiens API atau pengecualian beralasan`, () => {
      const daftar = klien(realm).filter((c) => !BAWAAN.has(c.clientId));
      for (const c of daftar) {
        // Keycloak menganggap standardFlowEnabled yang tidak ditulis = true; wajib eksplisit agar penggolongan pasti.
        expect(typeof c.standardFlowEnabled, `${realm}/${c.clientId}: standardFlowEnabled eksplisit`).toBe("boolean");
      }
      const login = daftar.filter((c) => c.standardFlowEnabled === true).map((c) => c.clientId).sort();
      expect(login).toEqual(Object.keys(KLIEN_LOGIN[realm] ?? {}).sort());
    });
  }

  const env = envContoh();
  for (const [realm, aturan] of Object.entries(KLIEN_LOGIN)) {
    for (const [cid, a] of Object.entries(aturan)) {
      if (!("audiensEnv" in a)) continue;
      it(`[${realm}] ${cid}: satu oidc-audience-mapper ke ${a.audiensEnv}, hanya access token`, () => {
        const audiens = env[a.audiensEnv] ?? "";
        expect(audiens, `${a.audiensEnv} di .env.example`).toMatch(/^rs-[a-z-]+-api$/);
        const k = klien(realm).find((c) => c.clientId === cid);
        expect(k, `${realm}/${cid} ada`).toBeDefined();
        // Mapper selain audience hanya dari daftar izin per klien (A32-T6: amr korporat, diuji realm-korporat-mfa.test.ts).
        const semua = k?.protocolMappers ?? [];
        const izin = MAPPER_TAMBAHAN[`${realm}/${cid}`] ?? [];
        expect(semua.filter((m) => m.protocolMapper !== "oidc-audience-mapper").map((m) => m.protocolMapper).sort(),
          `${realm}/${cid}: mapper tambahan sesuai daftar izin`).toEqual([...izin].sort());
        const pm = semua.filter((m) => m.protocolMapper === "oidc-audience-mapper");
        expect(pm, `${realm}/${cid}: protocolMappers audience`).toHaveLength(1);
        expect(pm[0]?.name).toBe(`audience-${audiens}`);
        expect(pm[0]?.protocolMapper).toBe("oidc-audience-mapper");
        expect(pm[0]?.config).toEqual({
          "included.custom.audience": audiens,
          "access.token.claim": "true",
          "id.token.claim": "false",
          "introspection.token.claim": "false",
          "lightweight.claim": "false",
        });
      });
    }
  }

  it("audiens API berbeda per realm (token satu realm tidak ditujukan ke API realm lain)", () => {
    const nilai = ["AUTH_PATIENT_AUDIENCE", "AUTH_ADMIN_AUDIENCE", "AUTH_CORPORATE_AUDIENCE", "AUTH_HEALTH_WORKER_AUDIENCE"].map((n) => env[n]);
    expect(new Set(nilai).size).toBe(nilai.length);
  });
});
