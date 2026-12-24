// Cuplikan tinjauan visual halaman bayar tiruan (SIMULASI, KEPUTUSAN-1773) untuk TD-1741 (judul panel VA memakai nama
// metode yang dipilih HR) dan TD-1742 (sesudah pembayaran diterima, "Kembali ke invoice" menjadi tombol utama). Bukan uji
// alur pembayaran: alur ujung-ke-ujung dengan DOKU simulasi sungguhan ada di korporat-bayar.spec.ts. Di sini jawaban BFF
// halaman simulasi diganti data sintetis (`page.route`) supaya tampilan dapat difoto tanpa mode simulasi di proses `api`;
// perilaku server diuji di apps/rs-backend/tests/corporate_gateway_payments.rs dan perilaku layar di
// web/korporat/src/komponen/tagihan/simulasi-pembayaran.test.tsx.
//
// Pakai: E2E_CUPLIKAN_SIMULASI=/jalur/absolut bash scripts/e2e-korporat.sh korporat-simulasi-cuplikan.spec.ts
// Tanpa variabel itu spesifikasi dilewati. Data sintetis (domain `uji.invalid`, nomor acak); tidak ada rahasia di halaman.

import { expect, test, type Page, type Route } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import { LABEL_DOKUMEN, aktivasiDariEmail, dataPerusahaan, daftarPerusahaan, jeda, masuk, masukPertama, unggahDokumen } from "./lib/alur.ts";
import { buatAdmin, passwordAcak } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru } from "./lib/mfa.ts";

const DIR = process.env["E2E_CUPLIKAN_SIMULASI"] ?? "";
test.skip(DIR === "", "cuplikan tinjauan visual: isi E2E_CUPLIKAN_SIMULASI=<direktori>");

const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;

const REF = "KP-261224-7K3QXP";
const NOMOR = "IV-261224-7K3QXP";
const ID_INVOICE = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const NAMA_METODE = "Virtual Account Bank Contoh";

function simulasi(status: "instruction_issued" | "captured"): Record<string, unknown> {
  const batas = new Date(Date.now() + 60 * 60_000).toISOString();
  return {
    metadata: { rc: RC.sukses, message: "Berhasil" },
    data: {
      gateway_order_ref: REF,
      b2b_invoice_id: ID_INVOICE,
      invoice_number: NOMOR,
      method_display_name: NAMA_METODE,
      attempt: {
        b2b_payment_attempt_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a20",
        method_code: "VIRTUAL_ACCOUNT_CONTOH",
        invoice_amount_idr: 3_052_500,
        fee_idr: 4_000,
        amount_idr: 3_056_500,
        status,
        created_at: new Date().toISOString(),
        expires_at: batas,
      },
    },
  };
}

async function jawab(r: Route, isi: Record<string, unknown>): Promise<void> {
  await r.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(isi) });
}

async function foto(p: Page, nama: string): Promise<void> {
  await p.addStyleTag({ content: ':root{--f-sans:"Liberation Sans",Arial,sans-serif !important}' });
  await p.evaluate(() => document.fonts.ready);
  for (const l of LEBAR) {
    await p.setViewportSize({ width: l.width, height: l.height });
    await p.evaluate(() => {
      window.scrollTo(0, 0);
    });
    await jeda(500);
    await p.screenshot({ path: `${DIR}/${nama}-${l.label}.png`, fullPage: true });
  }
  await p.setViewportSize({ width: 1440, height: 900 });
}

test("SC-1: halaman bayar VA SIMULASI memakai nama metode pilihan HR; sesudah diterima, Kembali ke invoice tombol utama", async ({ browser }) => {
  test.setTimeout(600_000);
  const verifikator = await buatAdmin("verifikator-simulasi", ["verifier"]);
  const vk = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta" });
  const vp = await vk.newPage();
  await masuk(vp, E2E.backoffice(), verifikator.akun);
  const data = dataPerusahaan("S");
  const hr = akunBaru(data.emailHr, passwordAcak());
  const k = await browser.newContext({ bypassCSP: true, locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: { width: 1440, height: 900 } });
  const p = await k.newPage();
  await p.goto(`${E2E.korporat()}/daftar`);
  await daftarPerusahaan(p, data);
  await aktivasiDariEmail(p, hr, new Set<string>());
  await masukPertama(p, E2E.korporat(), hr);
  await p.goto(`${E2E.korporat()}/verifikasi`);
  for (const [i, label] of LABEL_DOKUMEN.entries()) await unggahDokumen(p, label, 70 + i * 35);
  await vp.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await vp.getByRole("button", { name: `Buka pengajuan ${data.namaBadan}` }).click();
  await vp.getByRole("region", { name: "Detail perusahaan" }).getByRole("button", { name: "Setujui" }).click();
  await expect(vp.getByText("Perusahaan disetujui dan berstatus Aktif.")).toBeVisible();

  let diterima = false;
  await p.route(`**/bff/v1/corporate/payment-simulations/${REF}`, (r) => jawab(r, simulasi(diterima ? "captured" : "instruction_issued")));
  await p.route(`**/bff/v1/corporate/payment-simulations/${REF}/outcomes`, (r) => {
    diterima = true;
    return jawab(r, simulasi("captured"));
  });

  await p.goto(`${E2E.korporat()}/tagihan/simulasi-pembayaran/${REF}`);
  await expect(p.getByRole("heading", { name: `Bayar dengan ${NAMA_METODE}` })).toBeVisible();
  await expect(p.getByRole("region", { name: "Rincian pembayaran" }).getByText(NAMA_METODE)).toBeVisible();
  await expect(p.getByRole("link", { name: `Kembali ke invoice ${NOMOR}` })).not.toHaveClass(/rs-btn/);
  await foto(p, "simulasi-va-menunggu");

  await p.getByRole("button", { name: "Simulasikan pembayaran berhasil" }).click();
  await expect(p.getByText("Pembayaran simulasi diterima dan invoice berstatus Lunas.")).toBeVisible();
  const kembali = p.getByRole("link", { name: `Kembali ke invoice ${NOMOR}` });
  await expect(kembali).toHaveCount(1);
  await expect(kembali).toHaveClass(/rs-btn--primary/);
  await foto(p, "simulasi-va-diterima");
  await k.close();
  await vk.close();
});
