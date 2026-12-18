// Cuplikan dan pemeriksaan tampilan tema Keycloak realm `pasien` (tema `ruang-sehat-pasien`, tampilan Clean Care, desain
// owner Telegram 2026-12-18) untuk tinjauan visual terhadap paket desain (screenshots/now, screenshots/reference). Bukan
// uji perilaku spesifikasi; hanya berjalan bila E2E_CUPLIKAN=<direktori lokal> diisi, selain itu dilewati.
//
// Pakai: E2E_CUPLIKAN=/jalur/absolut bash scripts/e2e-korporat.sh pasien-login-cuplikan.spec.ts
//
// Per halaman: foto 360 px dan 412 px (ponsel) serta 1280 px (desktop), foto 360 px dengan teks diperbesar 200 %
// (halaman utama), axe-core (WCAG 2 A/AA), cincin fokus pada setiap elemen yang dapat difokus, ukuran target sentuh,
// tanpa gulir mendatar, dan tanpa permintaan jaringan ke luar origin Keycloak. Hasil ditulis ke <dir>/periksa.json.
//
// Data sintetis: pasien sekali pakai (email @uji.invalid, nomor +62812 acak). Isian password tersamar; kode WhatsApp
// yang salah "ZZZZZZ" hanya bila berbeda dari kode tetap run ini; daftar kode pemulihan ditutup `mask` saat difoto.

import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { createHash, randomBytes } from "node:crypto";
import { expect, test, type Browser, type BrowserContext, type Locator, type Page } from "@playwright/test";
import { jeda } from "./lib/alur.ts";
import { tautanAksi, tungguEmail } from "./lib/email.ts";
import { emailAcak, passwordAcak } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru, ketikKodeWa, nomorSintetis, type Akun } from "./lib/mfa.ts";
import { KLIEN_PASIEN, apiPasien, badanPendaftaran, oidcPasien, tungguPenggunaPasien } from "./lib/pasien.ts";

const DIR = process.env["E2E_CUPLIKAN"] ?? "";

test.describe.configure({ mode: "serial" });
test.skip(DIR === "", "cuplikan tinjauan visual: isi E2E_CUPLIKAN=<direktori>");

const LEBAR = [
  { label: "360", width: 360, height: 780 },
  { label: "412", width: 412, height: 915 },
  { label: "desktop", width: 1280, height: 860 },
] as const;

// axe-core: dependensi web/korporat yang sudah ada (bukan dependensi baru), dimuat sebagai berkas ke halaman uji.
const akar = join(dirname(fileURLToPath(import.meta.url)), "..");
const AXE = createRequire(join(akar, "korporat", "package.json")).resolve("axe-core/axe.min.js");

interface Hasil {
  halaman: string;
  pageId: string;
  axe: { id: string; impact: string | null; nodes: string[] }[];
  fokusTanpaCincin: string[];
  targetKecil: string[];
  gulirMendatar: Record<string, boolean>;
  teks200: { gulirMendatar: boolean; terpotong: string[] } | null;
}
const hasil: Hasil[] = [];
const permintaan = new Set<string>();
const akun: Akun = akunBaru(emailAcak("pasien-cuplikan"), passwordAcak());

async function konteks(browser: Browser): Promise<{ k: BrowserContext; p: Page }> {
  const k = await browser.newContext({
    locale: "id-ID",
    timezoneId: "Asia/Jakarta",
    viewport: { width: 360, height: 780 },
    deviceScaleFactor: 2,
    isMobile: false,
    hasTouch: true,
  });
  k.on("request", (r) => {
    const u = r.url();
    if (!u.startsWith(E2E.pasienRedirect())) permintaan.add(u.startsWith("data:") ? "data:" : new URL(u).origin);
  });
  return { k, p: await k.newPage() };
}

function urlMasuk(tambahan: Record<string, string> = {}): string {
  const verifier = randomBytes(48).toString("base64url");
  const q = new URLSearchParams({
    client_id: KLIEN_PASIEN,
    response_type: "code",
    redirect_uri: E2E.pasienRedirect(),
    scope: "openid",
    code_challenge: createHash("sha256").update(verifier).digest("base64url"),
    code_challenge_method: "S256",
    state: randomBytes(16).toString("base64url"),
    ...tambahan,
  });
  return `${oidcPasien("auth")}?${q.toString()}`;
}

/** Pemeriksaan di halaman (lebar 360 px): fokus, target sentuh, axe. */
async function periksa(p: Page, nama: string): Promise<Omit<Hasil, "gulirMendatar" | "teks200">> {
  const pageId = (await p.locator("body").getAttribute("data-page-id")) ?? "";
  // Cincin fokus: tab melalui semua elemen yang dapat difokus; garis luar atau bayangan pada elemen atau kotak isiannya.
  const fokusTanpaCincin: string[] = [];
  await p.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await p.locator("body").focus();
  const jumlah = await p.evaluate(
    () => [...document.querySelectorAll<HTMLElement>("a[href], button, input:not([type=hidden]), [tabindex='0']")].filter((e) => e.offsetParent !== null).length,
  );
  for (let i = 0; i < jumlah; i++) {
    await p.keyboard.press("Tab");
    const r = await p.evaluate(() => {
      const e = document.activeElement as HTMLElement | null;
      if (!e || e === document.body) return null;
      const terlihat = (x: Element | null): boolean => {
        if (!x) return false;
        const s = getComputedStyle(x);
        return (s.outlineStyle !== "none" && parseFloat(s.outlineWidth) > 0) || s.boxShadow !== "none";
      };
      const kotak = e.closest(".pf-v5-c-form-control");
      const ada = terlihat(e) || (kotak !== null && (terlihat(kotak) || getComputedStyle(kotak, "::before").borderTopWidth === "2px"));
      return { nama: `${e.tagName.toLowerCase()}#${e.id}.${[...e.classList].slice(0, 2).join(".")}`, ada };
    });
    if (r && !r.ada) fokusTanpaCincin.push(r.nama);
  }
  // Target sentuh minimal 48 px (brief: 48 px; tautan di dalam kalimat diberi bantalan).
  const targetKecil = await p.evaluate(() =>
    [...document.querySelectorAll<HTMLElement>("a[href], button, input:not([type=hidden]):not([type=checkbox]), [role=button]")]
      .filter((e) => e.offsetParent !== null)
      .map((e) => ({ e, r: e.getBoundingClientRect() }))
      .filter(({ r }) => r.height < 47.5)
      .map(({ e, r }) => `${e.tagName.toLowerCase()}#${e.id} "${e.textContent.trim().slice(0, 30)}" ${String(Math.round(r.width))}x${String(Math.round(r.height))}`),
  );
  await p.addScriptTag({ path: AXE });
  const axe = (await p.evaluate(async () => {
    const w = window as unknown as { axe: { run: (c: Document, o: object) => Promise<{ violations: { id: string; impact: string | null; nodes: { target: string[] }[] }[] }> } };
    const r = await w.axe.run(document, { runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"] } });
    return r.violations.map((v) => ({ id: v.id, impact: v.impact, nodes: v.nodes.map((n) => n.target.join(" ")) }));
  })) as Hasil["axe"];
  return { halaman: nama, pageId, axe, fokusTanpaCincin, targetKecil };
}

/** Perbesar semua teks 200 % (meniru pengaturan ukuran font ponsel), foto 360 px, laporkan gulir mendatar/terpotong. */
async function teks200(p: Page, nama: string): Promise<Hasil["teks200"]> {
  await p.setViewportSize({ width: 360, height: 780 });
  await p.evaluate(() => {
    const semua = [...document.querySelectorAll<HTMLElement>("body, body *")];
    const ukuran = semua.map((e) => {
      const s = getComputedStyle(e);
      return [parseFloat(s.fontSize), s.lineHeight === "normal" ? null : parseFloat(s.lineHeight)] as const;
    });
    semua.forEach((e, i) => {
      const [f, l] = ukuran[i] ?? [16, null];
      e.dataset["rsAsli"] = e.getAttribute("style") ?? "";
      e.style.fontSize = `${String(f * 2)}px`;
      if (l !== null) e.style.lineHeight = `${String(l * 2)}px`;
    });
  });
  await jeda(300);
  await p.screenshot({ path: `${DIR}/${nama}-360-teks200.png`, fullPage: true });
  const r = await p.evaluate(() => ({
    gulirMendatar: document.documentElement.scrollWidth > window.innerWidth + 1,
    terpotong: [...document.querySelectorAll<HTMLElement>("h1, p, label, a, button, span, li, div")]
      .filter((e) => e.offsetParent !== null && e.children.length === 0 && e.textContent.trim() !== "")
      .filter((e) => e.scrollWidth > e.clientWidth + 1 && getComputedStyle(e).overflowX !== "visible")
      .map((e) => `${e.tagName.toLowerCase()}#${e.id} "${e.textContent.trim().slice(0, 30)}"`),
  }));
  // Kembalikan gaya semula tanpa memuat ulang (muat ulang halaman hasil POST atau token aksi mengubah alur).
  await p.evaluate(() => {
    for (const e of document.querySelectorAll<HTMLElement>("[data-rs-asli]")) {
      const asli = e.dataset["rsAsli"] ?? "";
      if (asli === "") e.removeAttribute("style");
      else e.setAttribute("style", asli);
      delete e.dataset["rsAsli"];
    }
  });
  return r;
}

async function foto(p: Page, nama: string, opsi: { tutup?: Locator[]; teks?: boolean } = {}): Promise<void> {
  await p.evaluate(() => document.fonts.ready);
  await jeda(300);
  const gulirMendatar: Record<string, boolean> = {};
  for (const l of LEBAR) {
    await p.setViewportSize({ width: l.width, height: l.height });
    await jeda(250);
    gulirMendatar[l.label] = await p.evaluate(() => document.documentElement.scrollWidth > window.innerWidth + 1);
    await p.screenshot({ path: `${DIR}/${nama}-${l.label}.png`, fullPage: true, mask: opsi.tutup ?? [] });
  }
  await p.setViewportSize({ width: 360, height: 780 });
  const dasar = await periksa(p, nama);
  const t = opsi.teks === true && (opsi.tutup ?? []).length === 0 ? await teks200(p, nama) : null;
  hasil.push({ ...dasar, gulirMendatar, teks200: t });
  writeFileSync(`${DIR}/periksa.json`, JSON.stringify({ hasil, permintaanOrigin: [...permintaan].sort() }, null, 2));
}

test("PL-1: Masuk, galat password, Lupa password", async ({ browser }) => {
  const { k, p } = await konteks(browser);
  await p.goto(urlMasuk());
  await expect(p.locator("#kc-form-login")).toBeVisible();
  await foto(p, "01-login", { teks: true });

  await p.locator("#username").fill(emailAcak("tidak-ada"));
  await p.locator("#password").fill("bukan-password-sungguhan");
  await jeda();
  await p.locator("#kc-login").click();
  await expect(p.locator("#kc-login-error")).toBeVisible();
  await foto(p, "02-login-error", { teks: true });

  await p.locator('a[href*="reset-credentials"]').first().click();
  await expect(p.locator("#kc-reset-password-form")).toBeVisible();
  await foto(p, "03-lupa-password", { teks: true });
  await k.close();
});

test("PL-2: aktivasi pasien dari email (buat password, daftar WhatsApp, kode pemulihan, selesai, tautan terpakai)", async ({ browser }) => {
  test.setTimeout(300_000);
  akun.nomorWa = nomorSintetis();
  const r = await apiPasien("POST", "/patient/v1/registrations", undefined, await badanPendaftaran(akun, "Sari Cuplikan Sintetis"));
  expect(r.status, r.teks).toBe(202);
  await tungguPenggunaPasien(akun.email);
  const email = await tungguEmail(akun.email, new Set());
  const tautan = tautanAksi(email);

  const { k, p } = await konteks(browser);
  await p.goto(tautan);
  const sudah = new Set<string>();
  for (let i = 0; i < 14; i++) {
    await p.waitForLoadState("load");
    const pageId = (await p.locator("body").getAttribute("data-page-id")) ?? "";
    const enroll = p.locator("#kc-rs-wa-enroll-form");
    if (await p.locator("#kc-passwd-update-form").isVisible()) {
      await foto(p, "11-buat-password", { teks: true });
      await p.locator("#password-new").fill(akun.password);
      await p.locator("#password-confirm").fill(akun.password);
      await jeda();
      await p.locator("#kc-passwd-update-form").locator('[type="submit"]').first().click();
    } else if (await enroll.isVisible()) {
      const langkah = (await enroll.getAttribute("data-rs-wa-step")) ?? "";
      if (!sudah.has(langkah)) await foto(p, `12-daftar-wa-${langkah}`, { teks: langkah === "code" });
      sudah.add(langkah);
      await jeda();
      if (langkah === "confirm") await p.locator("#kc-rs-wa-send").click();
      else if (langkah === "code") {
        await ketikKodeWa(enroll);
        await p.locator("#kc-rs-wa-verify").click();
      } else if (langkah === "offer") await p.locator("#kc-rs-wa-codes").click();
      else throw new Error(`langkah tak terduga: ${langkah}`);
      await expect(p.locator(`#kc-rs-wa-enroll-form[data-rs-wa-step="${langkah}"]`)).toHaveCount(0);
    } else if (await p.locator("#kc-recovery-codes-settings-form").isVisible()) {
      await foto(p, "13-simpan-kode-pemulihan", { tutup: [p.locator("#kc-recovery-codes-list")] });
      const mentah = await p.locator('#kc-recovery-codes-settings-form input[name="generatedRecoveryAuthnCodes"]').inputValue();
      akun.kodePemulihan = mentah.split(",").map((x) => x.trim()).filter((x) => x !== "");
      await p.locator("#kcRecoveryCodesConfirmationCheck").check();
      await jeda();
      await p.locator("#saveRecoveryAuthnCodesBtn").click();
    } else if ((await p.locator('a[href*="action-token"]').count()) > 0) {
      await foto(p, `10-aktivasi-${pageId.replace(/^login-/, "")}`);
      await jeda();
      await p.locator('a[href*="action-token"]').first().click();
    } else {
      await foto(p, `14-selesai-${pageId.replace(/^login-/, "")}`, { teks: true });
      break;
    }
  }
  expect(akun.kodePemulihan.length).toBeGreaterThan(0);

  // Tautan aktivasi yang sudah dipakai: halaman galat/info tautan tidak berlaku.
  await p.goto(tautan);
  await p.waitForLoadState("load");
  const idTerpakai = ((await p.locator("body").getAttribute("data-page-id")) ?? "").replace(/^login-/, "");
  await foto(p, `15-tautan-terpakai-${idTerpakai}`, { teks: true });
  await k.close();
});

test("PL-3: kode WhatsApp, kode salah, pilih cara masuk, kode pemulihan, masuk ulang", async ({ browser }) => {
  test.setTimeout(300_000);
  const { k, p } = await konteks(browser);
  await p.goto(urlMasuk());
  await p.locator("#username").fill(akun.email);
  await p.locator("#password").fill(akun.password);
  await jeda();
  await p.locator("#kc-login").click();
  const form = p.locator("#kc-rs-wa-otp-form");
  await expect(form).toBeVisible();
  await foto(p, "04-kode-wa", { teks: true });

  const salah = E2E.kodeWa().toUpperCase() === "ZZZZZZ" ? "YYYYYY" : "ZZZZZZ";
  await ketikKodeWa(form, salah).catch(() => undefined);
  await jeda();
  await p.locator("#kc-rs-wa-otp-form #kc-login").click();
  await expect(p.locator("#kc-rs-wa-error")).toBeVisible();
  await foto(p, "05-kode-wa-salah", { teks: true });

  await jeda();
  await p.locator("#try-another-way").click();
  await expect(p.locator(".select-auth-container")).toBeVisible();
  await foto(p, "06-pilih-metode", { teks: true });

  await jeda();
  await p.locator(".select-auth-box-parent").filter({ hasText: "Kode pemulihan" }).first().click();
  await expect(p.locator("#kc-recovery-code-login-form")).toBeVisible();
  await foto(p, "07-kode-pemulihan", { teks: true });

  const kode = akun.kodePemulihan[0] ?? "";
  const selesai = p.waitForResponse((r) => (r.headers()["location"] ?? "").startsWith(E2E.pasienRedirect()), { timeout: 60_000 });
  await p.locator('#kc-recovery-code-login-form input[name="recoveryCodeInput"]').fill(kode);
  await jeda();
  await p.locator("#kc-recovery-code-login-form #kc-login").click();
  await selesai;

  // Masuk ulang sebelum aksi sensitif (prompt=login dengan sesi SSO aktif): Keycloak meminta password lagi.
  await p.goto(urlMasuk({ prompt: "login" }));
  await expect(p.locator("#kc-form-login #password")).toBeVisible();
  await foto(p, "08-masuk-ulang", { teks: true });

  // Halaman kedaluwarsa: kembali ke formulir yang sudah dikirim.
  await p.locator("#kc-form-login #password").fill(akun.password);
  await jeda();
  await p.locator("#kc-login").click();
  await expect(form).toBeVisible();
  await p.goBack();
  await p.waitForLoadState("load");
  const idKembali = ((await p.locator("body").getAttribute("data-page-id")) ?? "").replace(/^login-/, "");
  await foto(p, `09-kembali-${idKembali}`, { teks: true });
  await k.close();

  const luar = [...permintaan].filter((o) => o !== "data:" && o !== new URL(E2E.keycloak()).origin);
  expect(luar, "tanpa permintaan ke luar origin Keycloak").toEqual([]);
});
