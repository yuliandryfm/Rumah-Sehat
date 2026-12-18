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

// Tampilan Clean Care (desain owner, Telegram 2026-12-18; brief PROMPT.md paket desain keycloak/redesign).
const dirLogin = join(tema, "ruang-sehat-pasien", "login");
const template = tanpaKomentar(baca("ruang-sehat-pasien", "login", "template.ftl"));
const lupa = tanpaKomentar(baca("ruang-sehat-pasien", "login", "login-reset-password.ftl"));
const css = baca("ruang-sehat-pasien", "login", "resources", "css", "clean-care.css").replace(/\/\*[\s\S]*?\*\//g, "");
const properti = kunci(baca("ruang-sehat-pasien", "login", "theme.properties"));
const kepala = (t: string): string => /<!DOCTYPE html>[\s\S]*?<\/head>/.exec(t)?.[0] ?? "";
const badan = (t: string): string => /<body[\s\S]*<\/body>/.exec(t)?.[0] ?? "";
const tanpaVersi = (s: string | undefined): string | undefined => s?.replace(/\?v=[0-9a-f]+/g, "");

describe("tema ruang-sehat-pasien: tampilan Clean Care (desain owner 2026-12-18)", () => {
  test("stylesheet clean-care.css dimuat sesudah ruang-sehat.css; tanpa skrip tambahan", () => {
    expect(tanpaVersi(properti.get("styles"))).toBe("css/styles.css css/tokens.css css/ruang-sehat.css css/clean-care.css");
    expect(properti.has("scripts")).toBe(false);
  });

  test("<head> templat sama persis dengan turunan keycloak.v2 tema korporat (CSP dan skrip bawaan tidak berubah)", () => {
    const korporat = tanpaKomentar(baca("ruang-sehat-korporat", "login", "template.ftl"));
    expect(kepala(template)).not.toBe("");
    expect(kepala(template)).toBe(kepala(korporat));
  });

  test("badan templat dan Lupa password tanpa skrip sebaris, penangan event, atau tautan javascript: tambahan (NEGATIF)", () => {
    // Yang tersisa hanya bawaan keycloak.v2 yang tidak diubah: pemilih bahasa (tidak dirender, locales=id), tautan
    // "Coba cara lain" dan "ganti organisasi". Tema tidak menambah penangan atau skrip.
    const b = badan(template)
      .replace(`<a id="try-another-way" href="javascript:document.forms['kc-select-try-another-way-form'].requestSubmit()"`, "")
      .replace(`<a id="switch-organization" href="javascript:document.forms['kc-switch-organization-form'].requestSubmit()"`, "")
      .replace(`onchange="if (this.value) window.location.href=this.value"`, "");
    expect(b).not.toMatch(/\son[a-z]+=|javascript:|<script\b/i);
    expect(lupa).not.toMatch(/\son[a-z]+=|javascript:|<script\b/i);
  });

  test("id yang dipakai test dan E2E dijaga; Ganti = tautan biasa ke url.loginRestartFlowUrl", () => {
    for (const id of ["kc-header-wrapper", "kc-page-title", "kc-attempted-username", "reset-login", "kc-select-try-another-way-form", "try-another-way", "kc-info"]) {
      expect(template).toContain(`id="${id}"`);
    }
    expect(template).toContain('<a id="reset-login" class="rs-cc-akun__ganti" href="${url.loginRestartFlowUrl}"');
    expect(template).not.toContain('<input id="kc-attempted-username"');
  });

  test("email di baris akun disamarkan: huruf pertama dan domain saja (NEGATIF: nama pengguna utuh tidak dirender)", () => {
    expect(template).toContain("${rsSamarkan(auth.attemptedUsername!'')}");
    expect(template).not.toMatch(/\$\{auth\.attemptedUsername\}/);
    expect(template).toContain('nama[0..0] + "\\x2022\\x2022\\x2022\\x2022\\x2022" + nama[at..]');
  });

  test("ikon melayang hanya di halaman masuk pertama; ilustrasi dekoratif alt kosong", () => {
    expect(template).toContain('<#assign rsMasukAwal = pageId == "login" && !rsAdaAkun>');
    const ikon = [...template.matchAll(/img\/(ikon-[a-z]+\.svg)/g)].map((m) => m[1]);
    expect(ikon).toEqual(["ikon-chat.svg", "ikon-vaksin.svg", "ikon-toko.svg", "ikon-mental.svg"]);
    for (const m of template.matchAll(/<img class="rs-cc-ilustrasi"[^>]*>/g)) {
      expect(m[0]).toContain('alt="" aria-hidden="true"');
    }
    expect([...template.matchAll(/img\/(ilustrasi-[a-z]+\.svg)/g)].map((m) => m[1])).toEqual([
      "ilustrasi-otp.svg",
      "ilustrasi-lock.svg",
      "ilustrasi-security.svg",
      "ilustrasi-done.svg",
      "ilustrasi-timer.svg",
    ]);
  });

  test("Lupa password: formulir dan isian sama dengan bawaan, tombol Kirim tautan, penjelasan sebelum isian", () => {
    expect(lupa).toContain('<form id="kc-reset-password-form" class="${properties.kcFormClass!}" action="${url.loginAction}" method="post">');
    expect(lupa).toContain("<@field.input name=\"username\" label=label value=auth.attemptedUsername!'' autofocus=true />");
    expect(lupa).toContain('label="rsKirimTautan"');
    expect(lupa.indexOf("kc-reset-password-instruction")).toBeLessThan(lupa.indexOf("kc-reset-password-form"));
    expect(pesanPasien.get("rsKirimTautan")).toBe("Kirim tautan");
  });

  test("perubahan teks brief: nama brand menyambung, judul pendek, tanpa tanda « »", () => {
    expect(pesanPasien.get("loginAccountTitle")).toBe("Masuk ke RuangSehat");
    expect(pesanPasien.get("loginChooseAuthenticator")).toBe("Pilih cara masuk");
    expect(pesanPasien.get("auth-recovery-code-header")).toBe("Masuk dengan kode pemulihan");
    expect(pesanPasien.get("backToLogin")).toBe("Kembali ke halaman masuk");
    expect(pesanPasien.get("rsNamaMerek")).toBe("RuangSehat");
    expect(pesanPasien.get("rsTagline")).toBe("Satu ruang untuk kesehatan Anda.");
    for (const [k, v] of pesanPasien) expect(v, k).not.toMatch(/[«»]/);
    // Pesan seragam login (UP-73, US-103 AC2) tidak ditimpa tema ini.
    expect(pesanPasien.has("rsLoginGagal")).toBe(false);
    expect(pesanPasien.has("invalidUserMessage")).toBe(false);
  });

  test("setiap msg() di templat, Lupa password, dan halaman kode punya teks di tema pasien atau induknya", () => {
    const dipakai = new Set([...`${template}\n${lupa}`.matchAll(/msg\("([^"]+)"/g)].map((m) => m[1] ?? ""));
    const bawaanKeycloak = new Set(["languages", "doTryAnotherWay", "doSwitchOrganization", "requiredFields", "username", "usernameOrEmail"]);
    const hilang = [...dipakai].filter((k) => !pesanPasien.has(k) && !pesanInduk.has(k) && !bawaanKeycloak.has(k));
    expect(hilang).toEqual([]);
  });

  test("CSS: tanpa @import dan URL luar; font hanya Plus Jakarta Sans 400/800 dari ../fonts", () => {
    expect(css).not.toContain("@import");
    expect(css).not.toMatch(/https?:/);
    expect([...css.matchAll(/url\(\s*["']?(\.\.\/[^"')?]+)/g)].map((m) => m[1])).toEqual([
      "../fonts/jakarta-400.ttf",
      "../fonts/jakarta-800.ttf",
    ]);
    expect(css).toContain('--f-sans: "Plus Jakarta Sans"');
  });

  test("aset dari paket desain: berkas ada, SVG tanpa skrip, tautan, atau URL luar (NEGATIF)", () => {
    const svg = [
      "logo-mark.svg",
      "ikon-chat.svg",
      "ikon-vaksin.svg",
      "ikon-toko.svg",
      "ikon-mental.svg",
      "ilustrasi-otp.svg",
      "ilustrasi-lock.svg",
      "ilustrasi-security.svg",
      "ilustrasi-done.svg",
      "ilustrasi-timer.svg",
    ];
    for (const f of svg) {
      const isi = readFileSync(join(dirLogin, "resources", "img", f), "utf8");
      expect(isi, f).toMatch(/^<svg xmlns="http:\/\/www\.w3\.org\/2000\/svg"/);
      expect(isi.replace(/http:\/\/www\.w3\.org\/2000\/svg/g, ""), f).not.toMatch(/<script|href=|https?:|\son[a-z]+=|@import/i);
    }
  });

  test("font Plus Jakarta Sans berlisensi SIL OFL 1.1: teks lisensi di samping berkas font", () => {
    const ofl = readFileSync(join(dirLogin, "resources", "fonts", "OFL-PlusJakartaSans.txt"), "utf8");
    expect(ofl).toContain("Copyright 2020 The Plus Jakarta Sans Project Authors");
    expect(ofl).toContain("SIL OPEN FONT LICENSE Version 1.1");
    for (const f of ["jakarta-400.ttf", "jakarta-800.ttf"]) {
      expect(readFileSync(join(dirLogin, "resources", "fonts", f)).subarray(0, 4).toString("hex"), f).toBe("00010000");
    }
  });

  test("kontras pasangan warna Clean Care: teks >= 4.5:1 (judul besar >= 3:1)", () => {
    const warna = (nama: string): string => {
      const m = new RegExp(`--${nama}:\\s*(#[0-9a-f]{6})`).exec(css);
      if (!m?.[1]) throw new Error(nama);
      return m[1];
    };
    const lum = (h: string): number => {
      const c = [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16) / 255).map((x) => (x <= 0.03928 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4));
      return 0.2126 * (c[0] ?? 0) + 0.7152 * (c[1] ?? 0) + 0.0722 * (c[2] ?? 0);
    };
    const rasio = (a: string, b: string): number => {
      const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p);
      return ((x ?? 0) + 0.05) / ((y ?? 0) + 0.05);
    };
    const putih = "#ffffff";
    const pasangan: [string, string, number][] = [
      [putih, warna("cc-primary"), 4.5], // teks tombol utama
      [warna("cc-primary"), putih, 4.5], // tautan, tombol kedua
      [warna("cc-ink"), putih, 4.5],
      [warna("cc-muted"), putih, 4.5],
      [warna("cc-muted"), warna("cc-mint"), 4.5], // tagline di cahaya mint
      [warna("cc-muted"), warna("cc-soft"), 4.5], // catatan keamanan
      [warna("cc-ink"), warna("cc-mint"), 4.5], // kotak info
      [warna("cc-danger"), warna("cc-danger-bg"), 4.5], // pesan galat
      [warna("cc-primary"), warna("cc-mint"), 3], // nama brand 22 px 800 (teks besar)
      [putih, warna("cc-primary-tekan"), 4.5],
    ];
    for (const [a, b, min] of pasangan) expect(rasio(a, b), `${a} di ${b}`).toBeGreaterThanOrEqual(min);
  });
});
