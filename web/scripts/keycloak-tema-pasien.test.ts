// Test statis tema realm pasien `ruang-sehat-pasien` (CR-048 B48-T3, tampilan minimal B48-T6; KEPUTUSAN-1346). Tanpa
// Docker dan tanpa Keycloak (verify/CI): FreeMarker tidak dijalankan di sini. Perenderan sungguhan diuji keycloak-check
// (cek_halaman_wa_tema, cek_wa_enroll realm pasien) dan E2E pasien.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, test } from "vitest";

const akar = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const tema = join(akar, "infra", "keycloak", "themes");
const baca = (...p: string[]): string => readFileSync(join(tema, ...p), "utf8");
const tanpaKomentar = (ftl: string): string => ftl.replace(/<#--[\s\S]*?-->/g, "");

/** Kunci berkas properties (baris `kunci=nilai`, tanpa komentar). */
function kunci(isi: string): Map<string, string> {
  const m = new Map<string, string>();
  for (const b of isi.split("\n")) {
    if (b.trimStart().startsWith("#") || !b.includes("=")) continue;
    const i = b.indexOf("=");
    m.set(b.slice(0, i), b.slice(i + 1));
  }
  return m;
}

const otp = tanpaKomentar(baca("ruang-sehat-pasien", "login", "login-rs-wa-otp.ftl"));
const enroll = tanpaKomentar(baca("ruang-sehat-pasien", "login", "login-rs-wa-enroll.ftl"));
const pesanPasien = kunci(baca("ruang-sehat-pasien", "login", "messages", "messages_id.properties"));
const pesanInduk = kunci(baca("ruang-sehat", "login", "messages", "messages_id.properties"));
const pesanKorporat = kunci(baca("ruang-sehat-korporat", "login", "messages", "messages_id.properties"));
const emailPasien = kunci(baca("ruang-sehat-pasien", "email", "messages", "messages_id.properties"));
const realmPasien = JSON.parse(readFileSync(join(akar, "infra", "keycloak", "realms", "pasien.json"), "utf8")) as {
  loginTheme: string;
  emailTheme: string;
};
const realmAdmin = JSON.parse(readFileSync(join(akar, "infra", "keycloak", "realms", "admin.json"), "utf8")) as {
  loginTheme: string;
  emailTheme: string;
};

describe("tema ruang-sehat-pasien (CR-048 B48-T3)", () => {
  test("hanya realm pasien memakai tema ini; admin memakai tema Back Office turunan ruang-sehat (TOTP, TD-450; CR-055)", () => {
    expect([realmPasien.loginTheme, realmPasien.emailTheme]).toEqual(["ruang-sehat-pasien", "ruang-sehat-pasien"]);
    expect([realmAdmin.loginTheme, realmAdmin.emailTheme]).toEqual(["ruang-sehat-admin", "ruang-sehat"]);
    expect(kunci(baca("ruang-sehat-pasien", "login", "theme.properties")).get("parent")).toBe("ruang-sehat");
    expect(kunci(baca("ruang-sehat-pasien", "email", "theme.properties")).get("parent")).toBe("ruang-sehat");
  });

  test("tema ruang-sehat (induk tema admin) tidak memuat halaman atau teks kode WhatsApp", () => {
    expect([...pesanInduk.keys()].filter((k) => k.startsWith("rsWa"))).toEqual([]);
    expect(() => baca("ruang-sehat", "login", "login-rs-wa-otp.ftl")).toThrow();
    expect(() => baca("ruang-sehat", "login", "login-rs-wa-enroll.ftl")).toThrow();
  });

  test("ID dan nama isian sama dengan tema korporat (pemilih keycloak-check dan E2E)", () => {
    for (const s of ['id="kc-rs-wa-otp-form"', 'name="otp"', 'id="kc-login"', 'id="kc-rs-wa-resend" name="resend"']) {
      expect(otp).toContain(s);
    }
    for (const s of [
      'id="kc-rs-wa-enroll-form"',
      'data-rs-wa-step="${rsLangkah}"',
      'name="phone"',
      'name="otp"',
      'name="password"',
      'id="kc-rs-wa-send"',
      'id="kc-rs-wa-verify"',
      'id="kc-rs-wa-edit"',
      'id="kc-rs-wa-lanjut"',
      'id="kc-rs-wa-codes" name="recovery-codes" value="create"',
      'id="kc-rs-wa-skip" name="recovery-codes" value="skip"',
    ]) {
      expect(enroll).toContain(s);
    }
  });

  test("tombol Lewati kode pemulihan hanya bila mode realm bukan wajib (KEPUTUSAN-1341), juga di tema korporat", () => {
    const korporat = tanpaKomentar(baca("ruang-sehat-korporat", "login", "login-rs-wa-enroll.ftl"));
    for (const t of [enroll, korporat]) {
      expect(t).toMatch(/<#if !\(rsWaKodeWajib!false\)>\s*<button id="kc-rs-wa-skip"/);
    }
  });

  test("setiap msg() di templat punya teks di tema pasien atau induknya", () => {
    const dipakai = new Set([...`${otp}\n${enroll}`.matchAll(/msg\("([^"]+)"/g)].map((m) => m[1] ?? ""));
    const hilang = [...dipakai].filter((k) => !pesanPasien.has(k) && !pesanInduk.has(k));
    expect(hilang).toEqual([]);
  });

  test("kunci pesan provider yang dipakai korporat juga ada untuk pasien", () => {
    const rsWa = [...pesanKorporat.keys()].filter((k) => k.startsWith("rsWa"));
    expect(rsWa.length).toBeGreaterThan(20);
    expect(rsWa.filter((k) => !pesanPasien.has(k))).toEqual([]);
    for (const k of ["rsWaNomorTerdaftarSubject", "rsWaNomorTerdaftarBody", "rsWaNomorTerdaftarBodyHtml"]) {
      expect(emailPasien.has(k), k).toBe(true);
    }
  });

  test("teks pasien tanpa istilah HR dan tanpa aplikasi autentikator (NEGATIF)", () => {
    for (const [k, v] of [...pesanPasien, ...emailPasien]) {
      expect(v, k).not.toMatch(/Member Area|admin perusahaan|autentikator|HR\b/);
    }
    expect(pesanPasien.get("reauthenticate")).toContain("WhatsApp");
  });

  test("nomor hanya empat digit terakhir: templat tidak memantulkan nomor yang diketik", () => {
    expect(enroll).not.toMatch(/name="phone"[^>]*value=/);
    expect(`${otp}${enroll}`).not.toMatch(/rsWaPhone|rs_wa_phone/);
  });
});
