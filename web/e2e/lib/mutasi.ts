// Fixture E2E mutasi bank dan pelunasan (KHUSUS E2E, US-1910). Perusahaan Aktif + HR dibuat langsung lewat superuser
// database uji (pendaftaran dan verifikasi perusahaan sudah diuji di korporat-cr021.spec.ts); invoice Terbit lewat
// lib/tagihan.ts. Data sintetis. `lunasiLewatTransfer` melunasi invoice lewat layar Keuangan (bukan SQL) untuk spec yang
// membutuhkan pesanan lunas sungguhan (penjadwalan dan kehadiran, korporat-pelaksanaan.spec.ts).

import { randomBytes } from "node:crypto";
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { expect, type Page } from "@playwright/test";
import { pngSintetis } from "./alur.ts";
import { emailAcak, sql, uuidv7 } from "./fixture.ts";
import { E2E } from "./lingkungan.ts";

export interface PerusahaanUji {
  readonly id: string;
  readonly nama: string;
  readonly nib: string;
  readonly emailHr: string;
}

/** Perusahaan berstatus Aktif dengan satu akun HR (tanpa pengguna Keycloak; HR tidak masuk di spec ini). */
export function perusahaanAktifSql(awalan: string): PerusahaanUji {
  const hex = randomBytes(3).toString("hex").toUpperCase();
  const id = uuidv7();
  const akun = uuidv7();
  const nama = `PT ${awalan} Sintetis ${hex}`;
  const nib = String(9_100_000_000_000 + randomBytes(4).readUInt32BE(0));
  const emailHr = emailAcak(`hr-${awalan.toLowerCase()}`);
  sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin)
       VALUES (:'id', :'nama', :'nib', :'npwp', 'Jl. Uji Mutasi No. 1', '0210000000', 'active', 'self_registered');
     INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
       VALUES (:'akun', 'corporate_admin', 'korporat', :'subjek', :'email', 'active', now());
     INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES ('${uuidv7()}', :'akun', :'id');`,
    { id, nama, nib, npwp: `99${nib}`, akun, subjek: `e2e-${uuidv7()}`, email: emailHr },
  );
  return { id, nama, nib, emailHr };
}

/** Memajukan pesanan invoice `idInvoice` dari "Lunas, menunggu jadwal" ke Terjadwal (penjadwalan belum ada di rilis ini). */
export function jadwalkanPesanan(idInvoice: string): void {
  sql(
    E2E.dbSuperuser(),
    `BEGIN;
     CREATE TEMP TABLE j ON COMMIT DROP AS
       SELECT s.corporate_order_id AS pesanan, s.version AS v, s.corporate_client_id AS klien
         FROM app.b2b_invoice i JOIN app.corporate_order_state s ON s.corporate_order_id = i.corporate_order_id
        WHERE i.id = :'invoice' AND s.status = 'paid_awaiting_schedule';
     INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, correlation_id)
       SELECT '${uuidv7()}', pesanan, v + 1, 'paid_awaiting_schedule', 'scheduled', 'system', '${uuidv7()}' FROM j;
     UPDATE app.corporate_order_state s SET status = 'scheduled', version = j.v + 1 FROM j WHERE s.corporate_order_id = j.pesanan;
     COMMIT;`,
    { invoice: idInvoice },
  );
}

/** Tangkapan layar untuk laporan desain (hanya bila `E2E_TANGKAPAN` diisi; halaman ini tanpa rahasia uji). */
export async function tangkap(page: Page, nama: string): Promise<void> {
  const dir = process.env["E2E_TANGKAPAN"];
  if (dir === undefined || dir === "") return;
  mkdirSync(dir, { recursive: true });
  // Viewport setinggi halaman: elemen `position: sticky` (kaki alokasi) tampil di posisi sebenarnya, bukan menempel di
  // tepi bawah viewport awal seperti pada `fullPage`.
  const awal = page.viewportSize();
  const tinggi = await page.evaluate(() => document.documentElement.scrollHeight);
  if (awal !== null) await page.setViewportSize({ width: awal.width, height: Math.max(awal.height, tinggi) });
  await page.screenshot({ path: join(dir, `${nama}.png`) });
  if (awal !== null) await page.setViewportSize(awal);
}

/**
 * Melunasi invoice `inv` lewat jalur transfer bank Keuangan (US-1910) di Back Office, bukan lewat SQL, sehingga penjaga
 * database pelunasan dan jadwal (AB-83) berlaku: `pencatat` mencatat mutasi sebesar total dengan bukti transfer sintetis,
 * `penyetuju` (Keuangan lain, empat mata) menyetujui, pencatat mengalokasikan seluruh nominal ke invoice, lalu penyetuju
 * menyetujui alokasi sehingga invoice Lunas dan pesanan "Lunas, menunggu jadwal". Kedua halaman wajib dibuka dengan
 * `bypassCSP` (unggah bukti, pola backoffice-mutasi.spec.ts). Mengembalikan ID mutasi.
 */
export async function lunasiLewatTransfer(
  pencatat: Page,
  penyetuju: Page,
  inv: { readonly nomor: string; readonly total: number },
  namaPengirim: string,
): Promise<string> {
  const referensi = `LNS-E2E-${randomBytes(4).toString("hex").toUpperCase()}`;
  await pencatat.goto(`${E2E.backoffice()}/mutasi-bank`);
  await pencatat.getByRole("link", { name: "Catat mutasi" }).click();
  await expect(pencatat.getByRole("heading", { level: 1, name: "Catat mutasi" })).toBeVisible();
  await pencatat.getByLabel("Referensi bank").fill(referensi);
  await pencatat.getByLabel("Nominal (Rp)").fill(String(inv.total));
  await pencatat.getByLabel("Nama pengirim").fill(namaPengirim.toUpperCase());
  await pencatat.getByLabel("4 digit terakhir rekening pengirim").fill(String(918).padStart(4, "0")); // dibentuk dari angka agar tidak terbaca sebagai kode respons
  await pencatat.getByLabel("Berita transfer (opsional)").fill(inv.nomor);
  await pencatat.getByLabel("Berkas bukti transfer").setInputFiles({ name: "bukti-transfer.png", mimeType: "image/png", buffer: pngSintetis(93) });
  await pencatat.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }).click();
  await pencatat.waitForURL(/\/mutasi-bank\/[0-9a-f-]{36}\?baru=1$/);
  const idMutasi = /\/mutasi-bank\/([0-9a-f-]{36})/.exec(pencatat.url())?.[1] ?? "";

  await penyetuju.goto(`${E2E.backoffice()}/persetujuan-keuangan`);
  await penyetuju.getByRole("list", { name: "Menunggu persetujuan" }).getByRole("button", { name: new RegExp(referensi) }).click();
  await penyetuju.getByRole("button", { name: "Setujui" }).click();
  await penyetuju.getByLabel(/Saya sudah mencocokkan rekening tujuan/).check();
  await penyetuju.getByRole("button", { name: "Setujui" }).click();
  await expect(penyetuju.getByText(/Mutasi .* disetujui\./)).toBeVisible();

  await pencatat.goto(`${E2E.backoffice()}/mutasi-bank/${idMutasi}/alokasi`);
  // Berita transfer berisi nomor invoice: pencarian terisi otomatis (US-1910).
  await expect(pencatat.getByLabel("Cari invoice (nomor atau perusahaan)")).toHaveValue(inv.nomor);
  await expect(pencatat.getByLabel("Memuat invoice")).toHaveCount(0);
  await pencatat.getByLabel(`Pilih ${inv.nomor}`).check();
  await pencatat.getByLabel(`Nominal untuk ${inv.nomor}`).fill(String(inv.total));
  await pencatat.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }).click();
  await pencatat.waitForURL((u) => u.pathname === `/mutasi-bank/${idMutasi}`);

  await penyetuju.goto(`${E2E.backoffice()}/persetujuan-keuangan`);
  await penyetuju.getByRole("list", { name: "Menunggu persetujuan" }).getByRole("button", { name: new RegExp(`Alokasi.*${inv.nomor}`) }).first().click();
  await penyetuju.getByRole("checkbox").check();
  await penyetuju.getByRole("button", { name: "Setujui" }).click();
  await expect(penyetuju.getByText(/Lunas; pesanan Lunas, menunggu jadwal\./)).toBeVisible();
  return idMutasi;
}
