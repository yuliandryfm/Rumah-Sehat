// Pratinjau konten backoffice memakai renderer aman situs (US-1802 AC7, TD-25) dan gaya situs lewat stylesheet
// same-origin di bawah CSP ketat (TD-662): uji perilaku di peramban sungguhan, ditambah cuplikan desktop/ponsel bila
// E2E_CUPLIKAN=<direktori lokal> diisi (tinjauan visual).
//
// Pakai: bash scripts/e2e-korporat.sh backoffice-konten-pratinjau.spec.ts
//        E2E_CUPLIKAN=/jalur/absolut bash scripts/e2e-korporat.sh backoffice-konten-pratinjau.spec.ts
//
// Data sintetis saja; konten tidak disimpan (pratinjau dibangun di peramban dari isian formulir).

import { expect, test } from "@playwright/test";
import { jeda, masuk } from "./lib/alur.ts";
import { buatAdmin } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";

const DIR = process.env["E2E_CUPLIKAN"] ?? "";

const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;

const GAMBAR = "/v1/public/content/images/0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";

test("KP-1: pratinjau merender Markdown seperti situs; HTML mentah, tautan javascript:, dan gambar luar tidak aktif (US-1802 AC7, AC8)", async ({ browser }) => {
  const admin = await buatAdmin("konten-pratinjau", ["content"]);
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: { width: 1440, height: 900 } });
  const p = await k.newPage();
  const pelanggaranCsp: string[] = [];
  p.on("console", (m) => {
    if (/Content.Security.Policy/i.test(m.text())) pelanggaranCsp.push(m.text());
  });
  let dialog = false;
  p.on("dialog", (d) => {
    dialog = true;
    void d.dismiss();
  });
  await masuk(p, E2E.backoffice(), admin.akun);
  await p.goto(`${E2E.backoffice()}/konten/baru`);
  await p.getByLabel("Judul").fill("Tips menjaga kesehatan saat musim hujan");
  await p.getByLabel("Jenis").selectOption({ label: "Artikel" });
  await p.getByLabel("Kanal").selectOption({ label: "Situs" });
  await p.getByLabel("Isi (Markdown)").fill(
    [
      "# Persiapan di rumah",
      "Musim hujan sering membawa genangan. Beberapa langkah **sederhana** membantu keluarga tetap sehat:",
      "- Cuci tangan dengan sabun sebelum makan.\n- Simpan air minum dalam wadah tertutup.\n- Keringkan genangan di sekitar rumah.",
      "## Kapan berkonsultasi",
      "Bila demam tidak turun, konsultasikan dengan tenaga kesehatan. Baca juga [halaman layanan](/layanan) atau kirim pertanyaan ke [surel](mailto:halo@example.com).",
      `![Ilustrasi payung dan obat](${GAMBAR})`,
      "![Gambar luar](https://img.example.test/x.png)",
      "> Informasi ini bersifat umum dan bukan pengganti pemeriksaan.",
      "<script>window.__xss = 1</script>",
      "[klik di sini](javascript:window.__xss=1)",
    ].join("\n\n"),
  );

  const iframe = p.locator('iframe[title="Pratinjau konten"]');
  await expect(iframe).toBeVisible();
  const sandbox = ((await iframe.getAttribute("sandbox")) ?? "").split(/\s+/);
  expect(sandbox).not.toContain("allow-same-origin");
  expect(sandbox).not.toContain("allow-scripts");

  const f = p.frameLocator('iframe[title="Pratinjau konten"]');
  // Judul konten = h1; `#` di isi menjadi h2 dan `##` menjadi h3 (normalisasi judul situs, CR-033).
  await expect(f.getByRole("heading", { level: 1, name: "Tips menjaga kesehatan saat musim hujan" })).toBeVisible();
  await expect(f.getByRole("heading", { level: 2, name: "Persiapan di rumah" })).toBeVisible();
  await expect(f.getByRole("heading", { level: 3, name: "Kapan berkonsultasi" })).toBeVisible();
  await expect(f.locator("ul > li")).toHaveCount(3);
  await expect(f.locator("strong")).toHaveText("sederhana");
  await expect(f.locator("blockquote")).toContainText("bukan pengganti pemeriksaan");
  await expect(f.getByRole("link", { name: "halaman layanan" })).toHaveAttribute("href", "/layanan");
  await expect(f.getByRole("link", { name: "surel" })).toHaveAttribute("href", "mailto:halo@example.com");
  // Tautan javascript: tidak menjadi tautan; teksnya tetap tampil.
  await expect(f.getByRole("link", { name: "klik di sini" })).toHaveCount(0);
  await expect(f.locator("body")).toContainText("klik di sini");
  // Gambar endpoint publik = penanda berteks alternatif; gambar luar tidak dirender sama sekali; tidak ada <img>.
  await expect(f.getByText("[Gambar: Ilustrasi payung dan obat]")).toBeVisible();
  await expect(f.getByText("Gambar luar")).toHaveCount(0);
  await expect(f.locator("img, script, iframe")).toHaveCount(0);
  await expect(f.locator("body")).toContainText("<script>window.__xss = 1</script>");
  await jeda(1_000);
  expect(dialog).toBe(false);
  expect(await p.evaluate(() => (window as unknown as { __xss?: number }).__xss)).toBeUndefined();

  if (DIR !== "") {
    for (const l of LEBAR) {
      await p.setViewportSize({ width: l.width, height: l.height });
      await iframe.scrollIntoViewIfNeeded();
      await jeda(500);
      await p.screenshot({ path: `${DIR}/us1802-ac7-pratinjau-${l.label}.png`, fullPage: true });
      await iframe.screenshot({ path: `${DIR}/td662-pratinjau-${l.label}.png` });
    }
    await p.setViewportSize({ width: 1440, height: 900 });
  }

  // TD-662: gaya situs benar-benar diterapkan di dalam iframe walau CSP backoffice (diwarisi srcdoc) tanpa
  // 'unsafe-inline': stylesheet same-origin dimuat, tidak ada pelanggaran CSP, dan isi bergaya situs (bukan gaya bawaan
  // peramban). CSP tidak dilewati di konteks ini (tanpa bypassCSP). Gaya dibaca lewat frame Playwright, bukan dari
  // halaman induk (yang memang tidak dapat menjangkau iframe beroriginal buram).
  const csp = (await p.request.get(`${E2E.backoffice()}/konten/baru`, { maxRedirects: 0 })).headers()["content-security-policy"] ?? "";
  expect(csp).toMatch(/style-src 'self' 'nonce-[^']+';/);
  expect(csp).not.toMatch(/unsafe-inline/);
  await expect(f.locator('link[rel="stylesheet"]')).toHaveAttribute("href", "/pratinjau-situs.css");
  await expect(f.locator("style, [style]")).toHaveCount(0);
  await expect(f.locator(".situs-md")).toHaveCSS("display", "flex");
  await expect(f.locator("blockquote")).toHaveCSS("background-color", "rgb(223, 244, 237)"); // color.brand.mint
  await expect(f.locator("body")).toHaveCSS("background-color", "rgb(250, 251, 247)"); // color.bg.app
  await expect(f.locator("body")).toHaveCSS("margin", "0px");
  expect(pelanggaranCsp).toEqual([]);
  await k.close();
});
