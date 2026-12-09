// @vitest-environment jsdom
// Test statis dan perilaku tema login Back Office realm `admin` (CR-055 paket 2, arah 4 hijau, KEPUTUSAN-1576). Tanpa
// Docker dan tanpa Keycloak (verify/CI): FreeMarker tidak dijalankan; markup isian kode dirakit ulang di sini untuk
// menguji js/rsKodeAngka.js di jsdom. Perenderan sungguhan diuji infra/keycloak/test/keycloak_check.py (cek_tema_admin,
// cek_kode_kotak_admin) dan E2E login backoffice.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { runInThisContext } from "node:vm";
import { beforeEach, describe, expect, test } from "vitest";

const akar = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const tema = join(akar, "infra", "keycloak", "themes", "ruang-sehat-admin", "login");
const baca = (...p: string[]): string => readFileSync(join(...p), "utf8");
const tanpaKomentar = (ftl: string): string => ftl.replace(/<#--[\s\S]*?-->/g, "");
const sha = (...p: string[]): string => createHash("sha256").update(readFileSync(join(...p))).digest("hex");
/** Buang penanda versi ?v= (nilainya dijaga keycloak-versi-aset.test.ts). */
const tanpaVersi = (s: string | undefined): string | undefined => s?.replace(/\?v=[0-9a-f]+/g, "");

const properti = baca(tema, "theme.properties");
const template = tanpaKomentar(baca(tema, "template.ftl"));
const login = tanpaKomentar(baca(tema, "login.ftl"));
const otp = tanpaKomentar(baca(tema, "login-otp.ftl"));
const ikon = tanpaKomentar(baca(tema, "rs-ikon.ftl"));
const pesan = baca(tema, "messages", "messages_id.properties");
const css = baca(tema, "resources", "css", "backoffice.css");
const skrip = baca(tema, "resources", "js", "rsKodeAngka.js");
const tokens = baca(akar, "web", "packages", "ui", "src", "tokens.css");
const logoTsx = baca(akar, "web", "packages", "ui", "src", "Logo.tsx");
const templateKorporat = baca(akar, "infra", "keycloak", "themes", "ruang-sehat-korporat", "login", "template.ftl");

interface Realm {
  loginTheme: string;
  emailTheme: string;
  otpPolicyType: string;
  otpPolicyDigits: number;
  otpPolicyPeriod: number;
}
const realm = (nama: string): Realm =>
  JSON.parse(readFileSync(join(akar, "infra", "keycloak", "realms", `${nama}.json`), "utf8")) as Realm;

function nilai(isi: string, kunci: string): string | undefined {
  return isi
    .split("\n")
    .find((b) => !b.trimStart().startsWith("#") && b.startsWith(`${kunci}=`))
    ?.slice(kunci.length + 1)
    .trim();
}

const panjang = Number(nilai(properti, "rsKodePanjang"));

/** Bagian <head> templat (dari <!DOCTYPE sampai </head>). */
const kepala = (t: string): string => /<!DOCTYPE html>[\s\S]*?<\/head>/.exec(t)?.[0] ?? "";
/** Bagian <body> templat. */
const badan = (t: string): string => /<body[\s\S]*<\/body>/.exec(t)?.[0] ?? "";

describe("tema ruang-sehat-admin: realm dan pewarisan", () => {
  test("hanya realm admin memakai tema ini; tema email admin tetap ruang-sehat; pasien dan korporat tidak berubah", () => {
    expect([realm("admin").loginTheme, realm("admin").emailTheme]).toEqual(["ruang-sehat-admin", "ruang-sehat"]);
    expect(realm("pasien").loginTheme).toBe("ruang-sehat-pasien");
    expect(realm("korporat").loginTheme).toBe("ruang-sehat-korporat");
    expect(nilai(properti, "parent")).toBe("ruang-sehat");
    expect(nilai(properti, "locales")).toBe("id");
    expect(nilai(properti, "darkMode")).toBe("false");
    expect(tanpaVersi(nilai(properti, "styles"))).toBe("css/styles.css css/tokens.css css/ruang-sehat.css css/backoffice.css");
  });

  test("TD-592: tokens.css tema induk identik dengan web/packages/ui/src/tokens.css", () => {
    expect(baca(akar, "infra", "keycloak", "themes", "ruang-sehat", "login", "resources", "css", "tokens.css")).toBe(tokens);
  });

  test("font Instrument Sans dan lisensinya: berkas sama dengan web/backoffice (SRC-1000)", () => {
    expect(sha(tema, "resources", "fonts", "InstrumentSans-wght.woff2")).toBe(sha(akar, "web", "backoffice", "src", "app", "fonts", "InstrumentSans-wght.woff2"));
    expect(baca(tema, "resources", "fonts", "OFL-InstrumentSans.txt")).toContain("SIL Open Font License, Version 1.1");
  });
});

describe("tema ruang-sehat-admin: CSP dan skrip", () => {
  test("<head> templat sama persis dengan turunan keycloak.v2 tema korporat (skrip bawaan, tanpa tambahan)", () => {
    expect(kepala(template)).not.toBe("");
    expect(kepala(template)).toBe(kepala(templateKorporat));
  });

  test("badan halaman, login.ftl, login-otp.ftl, dan ikon tanpa skrip sebaris, penangan event, atau tautan javascript:", () => {
    for (const [nama, t] of [
      ["template body", badan(template)],
      ["login.ftl", login],
      ["login-otp.ftl", otp],
      ["rs-ikon.ftl", ikon],
    ] as const) {
      expect(t, nama).not.toMatch(/<script\b/i);
      expect(t, nama).not.toMatch(/\son[a-z]+=/i);
      expect(t, nama).not.toContain("javascript:");
    }
  });

  test("satu berkas skrip dari origin Keycloak, tanpa jaringan atau HTML dinamis", () => {
    expect(tanpaVersi(nilai(properti, "scripts"))).toBe("js/rsKodeAngka.js");
    expect(skrip).not.toMatch(/https?:\/\/|fetch\(|XMLHttpRequest|innerHTML|eval\(|new Function|localStorage|sessionStorage|console\./);
  });

  test("CSS tanpa @import dan tanpa URL luar; font hanya dari ../fonts", () => {
    expect(css).not.toContain("@import");
    expect(css.replace(/http:\/\/www\.w3\.org\/2000\/svg/g, "")).not.toMatch(/https?:/);
    expect([...css.matchAll(/url\(\s*["']?(\.\.\/fonts\/[^"')?]+)/g)].map((m) => m[1])).toEqual(["../fonts/InstrumentSans-wght.woff2"]);
  });

  test("setiap token warna yang dipakai CSS ada di tokens.css (tanpa nilai warna baru di tema)", () => {
    const dipakai = new Set([...css.matchAll(/var\((--(?:c|bo4h|e-bo4h)-[a-z0-9-]+)/g)].map((m) => m[1]));
    expect(dipakai.size).toBeGreaterThan(10);
    for (const t of dipakai) expect(tokens, t).toContain(`${t ?? ""}:`);
    expect(css).toContain("var(--bo4h-wm-gelap)");
    expect(css).toContain("var(--bo4h-pendar)");
    expect(css).toContain("var(--bo4h-pendar-daun)");
  });
});

describe("tema ruang-sehat-admin: tata letak arah 4 hijau", () => {
  test("watermark logo tepat satu, dekoratif, jalur sama dengan JALUR_LOGO (rumah + daun)", () => {
    const b = badan(template);
    expect(b.match(/data-watermark/g)).toHaveLength(1);
    expect(b).toContain('<div class="rs-watermark rs-watermark--gelap" aria-hidden="true" data-watermark="">');
    const jalur = (k: string): string => new RegExp(`${k}:\\s*"([^"]+)"`).exec(logoTsx)?.[1] ?? "-";
    expect(b).toContain(`<path d="${jalur("rumah")}"/>`);
    expect(b).toContain(`<path d="${jalur("daun")}"/>`);
    expect(css).toMatch(/@media print \{\s*\.rs-watermark,/);
  });

  test("id yang dipakai test dan E2E dijaga", () => {
    for (const id of ["kc-header-wrapper", "kc-page-title", "kc-attempted-username", "reset-login", "kc-select-try-another-way-form", "try-another-way", "kc-info"]) {
      expect(template).toContain(`id="${id}"`);
    }
    expect(template).toContain('<input type="hidden" name="tryAnotherWay" value="on"/>');
    expect(template).toContain('href="${url.loginRestartFlowUrl}"');
    expect(template).toContain('class="kc-feedback-text"');
  });

  test("teks rancangan ada di pesan tema; angka digit dan detik sama dengan kebijakan OTP realm", () => {
    const a = realm("admin");
    expect(nilai(pesan, "rsStripKartu")).toBe("Back Office · Staf internal");
    expect(nilai(pesan, "rsOtpJudul")).toBe("Masukkan kode autentikator");
    expect(nilai(pesan, "rsOtpBantuan")).toBe(
      `Buka aplikasi autentikator di ponsel Anda, lalu ketik ${String(a.otpPolicyDigits)} digit kode untuk Ruang Sehat Back Office.`,
    );
    expect(nilai(pesan, "rsOtpLabel")).toBe(`Kode ${String(a.otpPolicyDigits)} digit`);
    expect(nilai(pesan, "rsCatatanKode")).toMatch(new RegExp(`^Kode berganti setiap ${String(a.otpPolicyPeriod)} detik\\.`));
    expect(nilai(pesan, "rsBukanHr")).toBe("HR perusahaan? Halaman ini bukan untuk Anda.");
  });
});

describe("tema ruang-sehat-admin: kontrak formulir", () => {
  test("login.ftl: id dan nama isian bawaan, satu blok galat seragam tanpa aria-invalid", () => {
    for (const s of ['id="kc-form-login"', 'id="username" name="username"', 'id="password" name="password"', 'name="credentialId"', 'id="kc-login" name="login"', 'autocomplete="current-password"', 'for="username"', 'for="password"']) {
      expect(login).toContain(s);
    }
    expect(login.match(/id="kc-login-error"/g)).toHaveLength(1);
    expect(login).toContain('${msg("rsLoginGagal")}');
    expect(login).not.toContain("aria-invalid");
    expect(login).toContain("rsLangkah=1");
  });

  test("login-otp.ftl: satu isian otp angka, panjang = otpPolicyDigits realm admin, kotak aria-hidden", () => {
    const a = realm("admin");
    expect(a.otpPolicyType).toBe("totp");
    expect(panjang).toBe(a.otpPolicyDigits);
    expect(otp).toContain('id="kc-otp-login-form"');
    expect(otp.match(/<input\b[^>]*name="otp"/g)).toHaveLength(1);
    for (const s of ['id="otp" name="otp"', 'autocomplete="one-time-code"', 'inputmode="numeric"', 'maxlength="${panjang?c}"', "required", "autofocus"]) {
      expect(otp).toContain(s);
    }
    expect(otp).toContain("<#assign panjang = properties.rsKodePanjang?trim?number>");
    expect(otp).toMatch(/<div class="rs-kode__kotak" aria-hidden="true"><#list 1\.\.panjang as i><span class="rs-kode__sel"><\/span><\/#list><\/div>/);
    expect(otp).toContain('<label for="otp" class="rs-bo-label-isian">');
    expect(otp).toContain('<#if rsGagalKode> aria-invalid="true" aria-describedby="input-error-otp-code"</#if>');
    expect(otp).toContain('name="selectedCredentialId"');
    expect(otp).toContain('id="kc-cs-hint"');
    expect(otp).toContain("rsLangkah=2");
  });

  test("tanpa skrip kotak tersembunyi; kursor berkedip dimatikan saat prefers-reduced-motion", () => {
    expect(css).toMatch(/\.rs-kode__kotak \{\s*display: none;\s*\}/);
    expect(css).toMatch(/\.rs-kode--aktif \.rs-kode__kotak \{\s*display: grid;/);
    expect(css).toMatch(/@media \(prefers-reduced-motion: reduce\) \{\s*\.rs-kode__sel \{\s*transition: none;\s*\}\s*\.rs-kode__sel--aktif:not\(\.rs-kode__sel--isi\)::after \{\s*animation: none;/);
  });
});

/** Markup hasil login-otp.ftl untuk `n` kotak. */
function pasangHalaman(n: number, galat = false, maks = n): HTMLInputElement {
  const sel = Array.from({ length: n }, () => '<span class="rs-kode__sel"></span>').join("");
  document.body.innerHTML = `<form><label for="otp">Kode 6 digit</label>
    <div class="rs-kode${galat ? " rs-kode--galat" : ""}" data-rs-kode="${String(n)}">
      <input id="otp" name="otp" type="text" class="rs-bo-input rs-kode__isian" autocomplete="one-time-code" inputmode="numeric"
        maxlength="${String(maks)}"${galat ? ' aria-invalid="true"' : ""}>
      <div class="rs-kode__kotak" aria-hidden="true">${sel}</div>
    </div><button id="kc-login" type="submit">Masuk</button></form>`;
  runInThisContext(skrip, { filename: "rsKodeAngka.js" });
  const isian = document.getElementById("otp");
  if (!(isian instanceof HTMLInputElement)) throw new Error("isian tidak ada");
  return isian;
}

const kotak = (): string[] => [...document.querySelectorAll(".rs-kode__sel")].map((e) => e.textContent);
const aktif = (): number => [...document.querySelectorAll(".rs-kode__sel")].findIndex((e) => e.classList.contains("rs-kode__sel--aktif"));

function ketik(isian: HTMLInputElement, c: string): void {
  const sebelum = new InputEvent("beforeinput", { inputType: "insertText", data: c, cancelable: true, bubbles: true });
  if (!isian.dispatchEvent(sebelum)) return;
  const a = isian.selectionStart ?? isian.value.length;
  const b = isian.selectionEnd ?? a;
  const baru = isian.value.slice(0, a) + c + isian.value.slice(b);
  if (baru.length > isian.maxLength) return;
  isian.value = baru;
  isian.setSelectionRange(a + 1, a + 1);
  isian.dispatchEvent(new Event("input", { bubbles: true }));
}

function hapusMundur(isian: HTMLInputElement): void {
  const a = isian.selectionStart ?? 0;
  const b = isian.selectionEnd ?? a;
  const mulai = a === b ? Math.max(0, a - 1) : a;
  isian.value = isian.value.slice(0, mulai) + isian.value.slice(b);
  isian.setSelectionRange(mulai, mulai);
  isian.dispatchEvent(new Event("input", { bubbles: true }));
}

function tempel(isian: HTMLInputElement, teks: string): boolean {
  const e = new Event("paste", { cancelable: true, bubbles: true });
  Object.defineProperty(e, "clipboardData", { value: { getData: () => teks } });
  return isian.dispatchEvent(e);
}

describe("js/rsKodeAngka.js (jsdom)", () => {
  beforeEach(() => {
    document.body.innerHTML = "";
  });

  test("mengaktifkan kotak, isian tetap satu dan bernama otp; kotak aktif hanya saat fokus", () => {
    const isian = pasangHalaman(panjang);
    expect(document.querySelector(".rs-kode")?.classList.contains("rs-kode--aktif")).toBe(true);
    expect(document.querySelectorAll('input[name="otp"]')).toHaveLength(1);
    expect(kotak()).toEqual(Array<string>(panjang).fill(""));
    expect(aktif()).toBe(-1);
    isian.focus();
    expect(aktif()).toBe(0);
    isian.blur();
    expect(aktif()).toBe(-1);
  });

  test("hanya angka masuk; huruf, spasi, dan tanda hubung ditolak", () => {
    const isian = pasangHalaman(panjang);
    isian.focus();
    for (const c of "4a8- 1") ketik(isian, c);
    expect(isian.value).toBe("481");
    expect(kotak().slice(0, 4)).toEqual(["4", "8", "1", ""]);
    expect(aktif()).toBe(3);
  });

  test("backspace menghapus kotak sebelumnya", () => {
    const isian = pasangHalaman(panjang);
    isian.focus();
    for (const c of "481") ketik(isian, c);
    hapusMundur(isian);
    expect(isian.value).toBe("48");
    expect(aktif()).toBe(2);
  });

  test("tempel kode dengan spasi mengisi semua kotak; isi otomatis dirapikan", () => {
    const isian = pasangHalaman(panjang);
    isian.focus();
    expect(tempel(isian, " 123 456 ")).toBe(false);
    expect(isian.value).toBe("123456".slice(0, panjang));
    expect(kotak().join("")).toBe("123456".slice(0, panjang));
    isian.value = "98-76 54x";
    isian.dispatchEvent(new Event("input", { bubbles: true }));
    expect(isian.value).toBe("987654".slice(0, panjang));
  });

  test("NEGATIF: tempel teks tanpa angka tidak mengubah isian", () => {
    const isian = pasangHalaman(panjang);
    isian.focus();
    ketik(isian, "1");
    tempel(isian, "abc-def");
    expect(isian.value).toBe("1");
  });

  test("galat dari server: aria-invalid dan warna galat dilepas saat kode diubah", () => {
    const isian = pasangHalaman(panjang, true);
    expect(isian.getAttribute("aria-invalid")).toBe("true");
    isian.focus();
    ketik(isian, "7");
    expect(isian.hasAttribute("aria-invalid")).toBe(false);
    expect(document.querySelector(".rs-kode")?.classList.contains("rs-kode--galat")).toBe(false);
  });

  test("NEGATIF: jumlah kotak tidak sama dengan maxlength = tidak diaktifkan (isian biasa tetap dipakai)", () => {
    pasangHalaman(panjang, false, panjang + 1);
    expect(document.querySelector(".rs-kode")?.classList.contains("rs-kode--aktif")).toBe(false);
  });
});
