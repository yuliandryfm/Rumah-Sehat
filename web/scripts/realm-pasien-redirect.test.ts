// Rencana mobile D-02 (KEPUTUSAN-1391, KEPUTUSAN-1400): redirect URI klien publik `rs-pasien-mobile` mengikuti
// application ID aplikasi pasien. ADR-011 butir 7: tepat satu redirect per lingkungan, nilainya dari variabel
// lingkungan. RFC 8252 §7.1 [SRC-77]: skema private-use = nama domain terbalik (memuat titik, §8.4) dan hanya satu
// garis miring sesudah skema. Lokal/dev/demo/test memakai flavor dev; staging/production memakai ID rilis (diberikan
// skrip deploy, TD-481). Pemeriksaan hidup terhadap Keycloak (redirect terdaftar = nilai variabel) ada di
// infra/keycloak/test/keycloak_check.py.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const baca = (rel: string): string => readFileSync(join(root, rel), "utf8");

const VAR = "RS_KC_PASIEN_MOBILE_REDIRECT_URI";
const ID_RILIS = "id.ruangsehat.pasien";
const ID_DEV = `${ID_RILIS}.dev`;
const REDIRECT_RILIS = `${ID_RILIS}:/oauth2redirect`;
const REDIRECT_DEV = `${ID_DEV}:/oauth2redirect`;
// Nilai contoh lama sebelum D-02; tidak boleh tersisa di konfigurasi maupun test.
const CONTOH_LAMA = "com.example.ruangsehat";

// Berkas yang memberi atau memakai nilai redirect pasien di lingkungan lokal, CI, dan test.
const PEMBERI_NILAI_DEV = [
  ".env.example",
  "scripts/keycloak-check.sh",
  "scripts/e2e-korporat.sh",
  "web/packages/bff-auth/src/testing/keycloak.ts",
  "apps/rs-backend/tests/identity_keycloak_events.rs",
];
const DIPINDAI_CONTOH_LAMA = [
  ...PEMBERI_NILAI_DEV,
  "infra/local/compose.yaml",
  "infra/keycloak/README.md",
  "infra/keycloak/realms/pasien.json",
  "infra/keycloak/realms/admin.json",
  "infra/keycloak/realms/korporat.json",
  "infra/keycloak/realms/nakes.json",
  "infra/keycloak/test/keycloak_check.py",
  "web/e2e/pasien-wa.spec.ts",
  "web/e2e/lib/lingkungan.ts",
];

interface Klien {
  clientId: string;
  publicClient?: boolean;
  redirectUris?: string[];
  webOrigins?: string[];
  attributes?: Record<string, string>;
}

function klien(realm: string): Klien[] {
  return (JSON.parse(baca(`infra/keycloak/realms/${realm}.json`)) as { clients: Klien[] }).clients;
}

/** RFC 8252 §7.1 dan §8.4: skema nama domain terbalik (minimal satu titik), lalu `:/` dan path tanpa authority. */
function skemaPrivateUseSah(uri: string): boolean {
  return /^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+:\/[^/]/.test(uri);
}

describe("redirect klien rs-pasien-mobile (D-02)", () => {
  it("realm pasien: tepat satu redirect, dari variabel lingkungan, tanpa web origin", () => {
    const k = klien("pasien").find((c) => c.clientId === "rs-pasien-mobile");
    expect(k).toBeDefined();
    expect(k?.publicClient).toBe(true);
    expect(k?.attributes?.["pkce.code.challenge.method"]).toBe("S256");
    expect(k?.redirectUris).toEqual([`$(env:${VAR})`]);
    expect(k?.webOrigins).toEqual([]);
  });

  it("realm pasien: post logout redirect = redirect login yang sama, tepat satu, tanpa wildcard", () => {
    // Permintaan pemilik (Telegram 2026-12-09 08:10 UTC): RP-initiated logout aplikasi kembali ke aplikasi.
    // Keycloak 26.8.2: atribut `post.logout.redirect.uris`, beberapa nilai dipisah `##`, "+" = sertakan semua
    // redirectUris, "-" = tidak ada; atribut kosong = jatuh ke redirectUris (OIDCAdvancedConfigWrapper).
    // Dikunci eksplisit ke variabel yang sama agar tidak bergantung pada perilaku jatuh-ke-redirectUris itu.
    const k = klien("pasien").find((c) => c.clientId === "rs-pasien-mobile");
    const nilai = k?.attributes?.["post.logout.redirect.uris"];
    expect(nilai).toBe(`$(env:${VAR})`);
    expect(nilai).not.toContain("##");
    expect(nilai).not.toContain("*");
    expect(nilai).not.toMatch(/^[+-]$/);
  });

  it("tidak ada klien dengan post logout redirect berwildcard, '+', atau http di semua realm", () => {
    for (const realm of ["pasien", "admin", "korporat", "nakes"]) {
      for (const c of klien(realm)) {
        const nilai = c.attributes?.["post.logout.redirect.uris"];
        if (nilai === undefined) continue;
        for (const uri of nilai.split("##")) {
          expect(uri, `${realm}/${c.clientId}`).not.toContain("*");
          expect(uri.trim(), `${realm}/${c.clientId}`).not.toBe("+");
          expect(uri, `${realm}/${c.clientId}`).not.toMatch(/^http:/i);
        }
      }
    }
  });

  it("variabel redirect pasien hanya dipakai klien rs-pasien-mobile di semua realm", () => {
    for (const realm of ["pasien", "admin", "korporat", "nakes"]) {
      for (const c of klien(realm)) {
        if (realm === "pasien" && c.clientId === "rs-pasien-mobile") continue;
        expect(JSON.stringify(c), `${realm}/${c.clientId}`).not.toContain(VAR);
      }
    }
  });

  it("realm nakes (EN-17): klien rs-nakes-mobile publik, PKCE S256, tepat satu redirect dan post logout dari variabelnya sendiri", () => {
    const k = klien("nakes").find((c) => c.clientId === "rs-nakes-mobile");
    expect(k).toBeDefined();
    expect(k?.publicClient).toBe(true);
    expect(k?.attributes?.["pkce.code.challenge.method"]).toBe("S256");
    expect(k?.redirectUris).toEqual(["$(env:RS_KC_NAKES_MOBILE_REDIRECT_URI)"]);
    expect(k?.attributes?.["post.logout.redirect.uris"]).toBe("$(env:RS_KC_NAKES_MOBILE_REDIRECT_URI)");
    expect(k?.webOrigins).toEqual([]);
    for (const realm of ["pasien", "admin", "korporat", "nakes"]) {
      for (const c of klien(realm)) {
        if (realm === "nakes" && c.clientId === "rs-nakes-mobile") continue;
        expect(JSON.stringify(c), `${realm}/${c.clientId}`).not.toContain("RS_KC_NAKES_MOBILE_REDIRECT_URI");
      }
    }
  });

  it("nilai rilis dan dev memenuhi bentuk RFC 8252 §7.1 dan berasal dari application ID", () => {
    expect(skemaPrivateUseSah(REDIRECT_RILIS)).toBe(true);
    expect(skemaPrivateUseSah(REDIRECT_DEV)).toBe(true);
    expect(REDIRECT_RILIS.split(":")[0]).toBe(ID_RILIS);
    expect(REDIRECT_DEV.split(":")[0]).toBe(ID_DEV);
  });

  it("bentuk yang melanggar RFC 8252 §7.1 ditolak", () => {
    expect(skemaPrivateUseSah("ruangsehat:/oauth2redirect")).toBe(false); // tanpa titik (§8.4)
    expect(skemaPrivateUseSah(`${ID_RILIS}://oauth2redirect`)).toBe(false); // dua garis miring
    expect(skemaPrivateUseSah(`${ID_RILIS}:oauth2redirect`)).toBe(false); // tanpa garis miring
    expect(skemaPrivateUseSah("https://ruangsehat.id/oauth2redirect")).toBe(false); // bukan skema private-use
  });

  it("lokal, CI, dan test memakai redirect flavor dev, bukan rilis", () => {
    const env = /^RS_KC_PASIEN_MOBILE_REDIRECT_URI=(.*)$/m.exec(baca(".env.example"));
    expect(env?.[1]).toBe(REDIRECT_DEV);
    for (const rel of PEMBERI_NILAI_DEV) {
      const isi = baca(rel);
      expect(isi, rel).toContain(REDIRECT_DEV);
      expect(isi.includes(`"${REDIRECT_RILIS}"`) || isi.includes(`=${REDIRECT_RILIS}\n`), rel).toBe(false);
    }
  });

  it("nilai contoh lama com.example tidak tersisa", () => {
    for (const rel of DIPINDAI_CONTOH_LAMA) {
      expect(baca(rel), rel).not.toContain(CONTOH_LAMA);
    }
  });
});
