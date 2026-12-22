// US-1104 (Kelola keluhan), BR-062/BR-064/BR-065, KEPUTUSAN-564/567/580: uji ujung ke ujung di peramban sungguhan.
// Pasien diperankan test lewat API pasien (aplikasi mobile ada di repositori terpisah, CR-019; lib/pasien.ts); Layanan
// Pelanggan memakai layar Back Office dengan backend, enkripsi isi tiket (OpenBao Transit), relay audit, dan database
// audit sungguhan.
//
//   KL-1  AC1: tiket baru tampil di antrean urut dari yang terlama; Layanan Pelanggan membuka tiket, mengubah status
//         Baru → Diproses → Menunggu pasien, membalas; balasan pasien saat Menunggu pasien mengembalikan ke Diproses;
//         lalu Selesai. Filter status antrean "Belum selesai" (bawaan) dan "Selesai".
//   KL-2  AC3: pasien membalas tiket Selesai (dalam 7 hari) → tiket dibuka kembali ke Diproses dan tampil lagi di antrean.
//         Batas lewat 7 hari diuji di test Rust (jam tiruan, `support_complaints.rs`), tidak di E2E.
//   KL-3  AC2 (bertahap, KEPUTUSAN-564/567, TD-94): penerusan ke rekanan mati bawaan; layar menampilkan pesan
//         "belum diaktifkan" dan tidak ada baris penerusan. Portal rekanan (US-1203) belum ada di rilis ini.
//   KL-4  KU-03 + KEPUTUSAN-580: akun tanpa sub-peran Layanan Pelanggan tidak melihat menu, layar menolak, API 403;
//         membuka isi tiket oleh staf tercatat E-05 tanpa teks pesan; membuka antrean tidak diaudit.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-keluhan.spec.ts` (stack sekali pakai; KEPUTUSAN-816,
// KEPUTUSAN-820), bukan oleh vitest atau scripts/verify.sh. Mode serial. Data sintetis. Cuplikan layar opsional:
// E2E_CUPLIKAN=<direktori lokal>.

import { randomUUID } from "node:crypto";
import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { masuk } from "./lib/alur.ts";
import { sqlAudit, tungguRelayAudit } from "./lib/audit.ts";
import { bff } from "./lib/bff.ts";
import { cuplik } from "./lib/cuplikan.ts";
import { buatAdmin, sql } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { apiPasien, pasienAktif, type PasienAktif } from "./lib/pasien.ts";

test.describe.configure({ mode: "serial" });

const konteks: BrowserContext[] = [];
/** Teks pesan sintetis unik per run; dipakai untuk memastikan teks pesan tidak pernah masuk audit trail. */
const PENANDA = `Uji${randomUUID().slice(0, 8)}`;
const TEKS_1 = `Pembayaran pesanan saya terpotong dua kali (${PENANDA} satu).`;
const TEKS_2 = `Jadwal kunjungan berubah tanpa pemberitahuan (${PENANDA} dua).`;
const BALASAN_CS = `Mohon kirim tanggal transaksi (${PENANDA} balasan).`;
const BALASAN_PASIEN = `Tanggalnya kemarin sore (${PENANDA} jawab).`;
const BUKA_LAGI = `Dana belum kembali juga (${PENANDA} buka lagi).`;

interface Tiket {
  readonly id: string;
  readonly nomor: string;
}

let pasien: PasienAktif;
let pCs: Page;
let pKonten: Page;
let csId = "";
let t1: Tiket;
let t2: Tiket;

async function halamanBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: { width: 1440, height: 900 } });
  konteks.push(k);
  return k.newPage();
}

async function buatTiket(kategori: string, teks: string): Promise<Tiket> {
  const r = await apiPasien("POST", "/patient/v1/complaints", pasien.token.access, { category: kategori, body: teks });
  expect(r.status, r.teks).toBe(201);
  const d = (JSON.parse(r.teks) as { data: { ticket_id: string; ticket_number: string; status: string } }).data;
  expect(d.status).toBe("new");
  return { id: d.ticket_id, nomor: d.ticket_number };
}

async function tiketPasien(id: string): Promise<{ status: string; can_reply: boolean; messages: { body?: string | null }[] }> {
  const r = await apiPasien("GET", `/patient/v1/complaints/${id}`, pasien.token.access);
  expect(r.status, r.teks).toBe(200);
  return (JSON.parse(r.teks) as { data: { status: string; can_reply: boolean; messages: { body?: string | null }[] } }).data;
}

async function balasPasien(id: string, teks: string): Promise<{ ticket_status: string; reopened: boolean }> {
  const r = await apiPasien("POST", `/patient/v1/complaints/${id}/replies`, pasien.token.access, { body: teks });
  expect(r.status, r.teks).toBe(201);
  return (JSON.parse(r.teks) as { data: { ticket_status: string; reopened: boolean } }).data;
}

function barisAntrean(p: Page) {
  return p.getByRole("table", { name: "Antrean keluhan pasien" }).locator("tbody tr");
}

/** Membuka antrean dari menu dan menunggu tabel (atau kartu kosong) tampil. */
async function bukaAntrean(p: Page): Promise<void> {
  // Back Office dibuka lewat pilihan aplikasi (CR-063): menu Keluhan ada di Aplikasi Pasien.
  await p.goto(`${E2E.backoffice()}/aplikasi/pasien`);
  await p.getByRole("navigation", { name: "Menu" }).getByRole("link", { name: /^Keluhan/ }).click();
  await expect(p.getByRole("heading", { level: 1, name: "Keluhan pasien" })).toBeVisible();
  await expect(p.getByLabel("Memuat antrean")).toHaveCount(0);
}

async function ubahStatus(label: string): Promise<void> {
  await pCs.getByRole("region", { name: "Ubah status" }).getByRole("button", { name: label, exact: true }).click();
  await expect(pCs.getByText(`Status diubah menjadi ${label}.`)).toBeVisible();
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(600_000);
  const pPasien = await halamanBaru(browser);
  pasien = await pasienAktif(pPasien, "pasien-keluhan", "Rina Pasien Sintetis");
  const [cs, konten] = [await buatAdmin("cs-keluhan", ["customer_service"]), await buatAdmin("konten-keluhan", ["content"])];
  csId = cs.accountId;
  pCs = await halamanBaru(browser);
  await masuk(pCs, E2E.backoffice(), cs.akun);
  pKonten = await halamanBaru(browser);
  await masuk(pKonten, E2E.backoffice(), konten.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("KL-1: antrean terlama dulu; Layanan Pelanggan mengubah status, membalas, dan menutup tiket (AC1)", async () => {
  test.setTimeout(240_000);
  t1 = await buatTiket("payment", TEKS_1);
  t2 = await buatTiket("service", TEKS_2);

  await bukaAntrean(pCs);
  const baris = barisAntrean(pCs);
  const nomor = await baris.locator("th").allInnerTexts();
  expect(nomor.indexOf(t1.nomor)).toBeGreaterThanOrEqual(0);
  expect(nomor.indexOf(t2.nomor)).toBeGreaterThan(nomor.indexOf(t1.nomor));
  // Urutan antrean sama dengan database: waktu masuk status menaik (terlama dulu).
  const urutDb = sql(
    E2E.dbSuperuser(),
    `SELECT string_agg(t.ticket_number, ',' ORDER BY s.updated_at, s.complaint_ticket_id)
       FROM app.complaint_ticket_state s JOIN app.complaint_ticket t ON t.id = s.complaint_ticket_id WHERE s.status <> 'closed'`,
  );
  expect(nomor).toEqual(urutDb.split(","));
  const b1 = baris.filter({ hasText: t1.nomor });
  await expect(b1).toContainText("Pembayaran");
  await expect(b1).toContainText("Baru");
  // Antrean tidak memuat isi keluhan (isi hanya di halaman tiket).
  await expect(pCs.getByText(TEKS_1)).toHaveCount(0);
  await cuplik(pCs, "keluhan-antrean");

  await b1.getByRole("link", { name: `Buka tiket ${t1.nomor}` }).click();
  await expect(pCs.getByRole("heading", { level: 1, name: `Tiket ${t1.nomor}` })).toBeVisible();
  await expect(pCs.getByText(TEKS_1)).toBeVisible();
  const idPasien = sql(E2E.dbSuperuser(), "SELECT patient_id::text FROM app.complaint_ticket WHERE id = :'id'", { id: t1.id });
  await expect(pCs.getByText(idPasien, { exact: true })).toBeVisible();
  const ubah = pCs.getByRole("region", { name: "Ubah status" });
  // Dari Baru: hanya Diproses, Menunggu pasien, Selesai (tidak ke Baru).
  await expect(ubah.getByRole("button")).toHaveText(["Diproses", "Menunggu pasien", "Selesai"]);
  await cuplik(pCs, "keluhan-tiket-baru");

  await ubahStatus("Diproses");
  await ubahStatus("Menunggu pasien");
  await pCs.getByLabel("Balasan ke pasien").fill(BALASAN_CS);
  await pCs.getByRole("button", { name: "Kirim balasan" }).click();
  await expect(pCs.getByText("Balasan terkirim ke pasien.")).toBeVisible();
  await expect(pCs.getByRole("region", { name: "Percakapan" }).getByText(BALASAN_CS)).toBeVisible();
  // Balasan kosong ditolak di layar.
  await pCs.getByRole("button", { name: "Kirim balasan" }).click();
  await expect(pCs.getByText("Teks wajib diisi.")).toBeVisible();

  // Pasien melihat balasan dan menjawab: Menunggu pasien → Diproses (KEPUTUSAN-561).
  const lihat = await tiketPasien(t1.id);
  expect(lihat.status).toBe("awaiting_patient");
  expect(lihat.messages.map((m) => m.body)).toEqual([TEKS_1, BALASAN_CS]);
  expect(await balasPasien(t1.id, BALASAN_PASIEN)).toEqual(expect.objectContaining({ ticket_status: "in_progress", reopened: false }));
  await pCs.reload();
  await expect(pCs.getByRole("region", { name: "Percakapan" }).getByText(BALASAN_PASIEN)).toBeVisible();
  await expect(ubah.getByRole("button")).toHaveText(["Menunggu pasien", "Selesai"]);

  await ubahStatus("Selesai");
  await expect(pCs.getByText("Tiket Selesai. Tiket dibuka kembali otomatis bila pasien membalas dalam 7 hari sejak ditutup.")).toBeVisible();
  await expect(ubah.getByRole("button")).toHaveCount(0);
  await expect(pCs.getByLabel("Balasan ke pasien")).toHaveCount(0);
  const riwayat = pCs.getByRole("table", { name: "Riwayat status tiket" }).locator("tbody tr");
  await expect(riwayat).toHaveCount(5);
  await expect(riwayat.locator("td:nth-child(3)")).toHaveText(["Baru", "Diproses", "Menunggu pasien", "Diproses", "Selesai"]);
  await expect(riwayat.locator("td:nth-child(4)")).toHaveText(["Pasien", "Layanan Pelanggan", "Layanan Pelanggan", "Pasien", "Layanan Pelanggan"]);
  await cuplik(pCs, "keluhan-tiket-selesai");

  // Antrean bawaan (Belum selesai) tanpa t1; filter Selesai menampilkannya.
  await bukaAntrean(pCs);
  await expect(barisAntrean(pCs).filter({ hasText: t1.nomor })).toHaveCount(0);
  await expect(barisAntrean(pCs).filter({ hasText: t2.nomor })).toHaveCount(1);
  await pCs.getByLabel("Status", { exact: true }).selectOption("closed");
  await expect(barisAntrean(pCs).filter({ hasText: t1.nomor })).toContainText("Selesai");
  await expect(barisAntrean(pCs).filter({ hasText: t2.nomor })).toHaveCount(0);

  // NEGATIF: transisi tidak sah dari Selesai ditolak API (409), status tidak berubah.
  const r = await bff(pCs, "POST", `/backoffice/v1/complaints/${t1.id}/status`, { to_status: "in_progress" });
  expect(r.status).toBe(409);
  expect((await tiketPasien(t1.id)).status).toBe("closed");
});

test("KL-2: balasan pasien dalam 7 hari membuka kembali tiket Selesai (AC3)", async () => {
  const sebelum = await tiketPasien(t1.id);
  expect(sebelum.can_reply).toBe(true);
  expect(await balasPasien(t1.id, BUKA_LAGI)).toEqual(expect.objectContaining({ ticket_status: "in_progress", reopened: true }));
  await bukaAntrean(pCs);
  const b1 = barisAntrean(pCs).filter({ hasText: t1.nomor });
  await expect(b1).toContainText("Diproses");
  // Dibuka kembali = masuk status baru sekarang, jadi berada di belakang t2 (terlama dulu).
  const nomor = await barisAntrean(pCs).locator("th").allInnerTexts();
  expect(nomor.indexOf(t1.nomor)).toBeGreaterThan(nomor.indexOf(t2.nomor));
  await b1.getByRole("link", { name: `Buka tiket ${t1.nomor}` }).click();
  await expect(pCs.getByRole("region", { name: "Percakapan" }).getByText(BUKA_LAGI)).toBeVisible();
  const riwayat = pCs.getByRole("table", { name: "Riwayat status tiket" }).locator("tbody tr");
  await expect(riwayat.last().locator("td:nth-child(2)")).toHaveText("Selesai");
  await expect(riwayat.last().locator("td:nth-child(3)")).toHaveText("Diproses");
  await expect(riwayat.last().locator("td:nth-child(4)")).toHaveText("Pasien");
});

test("KL-3: penerusan ke rekanan belum diaktifkan; tidak ada penanda penerusan (AC2 bertahap)", async () => {
  await pCs.goto(`${E2E.backoffice()}/keluhan/${t2.id}`);
  await expect(pCs.getByRole("heading", { level: 1, name: `Tiket ${t2.nomor}` })).toBeVisible();
  const rekanan = pCs.getByRole("region", { name: "Rekanan" });
  await expect(rekanan.getByText("Tiket belum diteruskan ke rekanan.")).toBeVisible();
  await expect(rekanan.getByRole("heading", { name: "Catat tanggapan rekanan" })).toHaveCount(0);
  // Isian salah ditolak di layar.
  await rekanan.getByRole("button", { name: "Teruskan" }).click();
  await expect(rekanan.getByText(/ID rekanan harus berupa UUID/)).toBeVisible();
  await expect(rekanan.getByText("Catatan untuk rekanan wajib diisi.")).toBeVisible();
  // Isian sah: API menjawab penerusan nonaktif (COMPLAINT_PARTNER_FORWARDING_ENABLED bawaan false).
  await rekanan.getByLabel("ID rekanan").fill(randomUUID());
  await rekanan.getByLabel("Catatan untuk rekanan").fill("Mohon cek jadwal kunjungan pesanan ini.");
  await rekanan.getByRole("button", { name: "Teruskan" }).click();
  await expect(pCs.getByText("Penerusan tiket ke rekanan belum diaktifkan. Hubungi tim teknis bila penerusan diperlukan.")).toBeVisible();
  await cuplik(pCs, "keluhan-penerusan-nonaktif");
  expect(sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.complaint_ticket_forward WHERE complaint_ticket_id = :'id'", { id: t2.id })).toBe("0");
});

test("KL-4: tanpa sub-peran Layanan Pelanggan ditolak; staf membuka isi tiket tercatat E-05 tanpa teks pesan", async () => {
  // CR-063 (TD-1043): periksa menu di Aplikasi Pasien (pemilik menu Keluhan), bukan di pilihan aplikasi.
  await pKonten.goto(`${E2E.backoffice()}/aplikasi/pasien`);
  await expect(pKonten.getByRole("heading", { level: 1 })).toBeVisible();
  await expect(pKonten.getByRole("navigation", { name: "Menu" }).getByRole("link", { name: /^Keluhan pasien/ })).toHaveCount(0);
  await pKonten.goto(`${E2E.backoffice()}/keluhan`);
  await expect(pKonten.getByText("Akun Anda tidak memiliki sub-peran Layanan Pelanggan untuk mengelola keluhan pasien.")).toBeVisible();
  await pKonten.goto(`${E2E.backoffice()}/keluhan/${t1.id}`);
  await expect(pKonten.getByText("Akun Anda tidak memiliki sub-peran Layanan Pelanggan untuk mengelola keluhan pasien.")).toBeVisible();
  await expect(pKonten.getByText(TEKS_1)).toHaveCount(0);
  for (const [metode, jalur, badan] of [
    ["GET", "/backoffice/v1/complaints", undefined],
    ["GET", `/backoffice/v1/complaints/${t1.id}`, undefined],
    ["POST", `/backoffice/v1/complaints/${t2.id}/status`, { to_status: "closed" }],
    ["POST", `/backoffice/v1/complaints/${t2.id}/replies`, { body: "Tidak berwenang" }],
  ] as const) {
    expect((await bff(pKonten, metode, jalur, badan)).status, `${metode} ${jalur}`).toBe(403);
  }
  expect((await tiketPasien(t2.id)).status).toBe("new");

  // E-05: setiap pembukaan isi tiket oleh Layanan Pelanggan (KEPUTUSAN-580): aktor staf, objek tiket, subjek = penerima
  // layanan pemilik akun pasien. Pasien membuka tiketnya sendiri tidak diaudit. Teks pesan tidak pernah masuk audit.
  // TD-651: hitungan diukur sebagai selisih terhadap keadaan awal skenario ini, tidak bergantung pada jumlah pembukaan
  // di KL-1/KL-2/KL-3. Membuka antrean tidak diaudit; membuka satu tiket menambah tepat satu E-05 (build produksi,
  // satu GET detail per muat halaman).
  await tungguRelayAudit();
  const n = (id: string, aktor: string): number =>
    Number(
      sqlAudit(
        `SELECT count(*) FROM audit.audit_event WHERE event_code = 'e_05' AND object_type = 'complaint_ticket'
            AND object_id = :'id' AND actor_account_id = :'aktor' AND outcome = 'success' AND subject_count = 1`,
        { id, aktor },
      ),
    );
  const awal1 = n(t1.id, csId);
  const awal2 = n(t2.id, csId);
  await bukaAntrean(pCs);
  await expect(barisAntrean(pCs).filter({ hasText: t1.nomor })).toHaveCount(1);
  await tungguRelayAudit();
  expect(n(t1.id, csId), "membuka antrean tidak diaudit").toBe(awal1);
  expect(n(t2.id, csId), "membuka antrean tidak diaudit").toBe(awal2);
  for (const t of [t1, t2]) {
    await pCs.goto(`${E2E.backoffice()}/keluhan/${t.id}`);
    await expect(pCs.getByRole("heading", { level: 1, name: `Tiket ${t.nomor}` })).toBeVisible();
    await expect(pCs.getByRole("region", { name: "Percakapan" })).toBeVisible();
  }
  await tungguRelayAudit();
  expect(n(t1.id, csId), "E-05 pembukaan tiket 1").toBe(awal1 + 1);
  expect(n(t2.id, csId), "E-05 pembukaan tiket 2").toBe(awal2 + 1);
  expect(n(t1.id, pasien.accountId)).toBe(0);
  expect(
    sqlAudit("SELECT count(*) FROM audit.audit_event WHERE object_type = 'complaint_ticket' AND actor_account_id = :'p'", { p: pasien.accountId }),
  ).toBe("0");
  const isiAudit = sqlAudit("SELECT coalesce(string_agg(row_to_json(e)::text, E'\\n'), '') FROM audit.audit_event e");
  expect(isiAudit.includes(PENANDA), "teks pesan keluhan muncul di audit").toBe(false);
  // Isi tiket di database aplikasi terenkripsi: teks polos tidak tersimpan.
  const isiApp = sql(E2E.dbSuperuser(), "SELECT coalesce(string_agg(row_to_json(m)::text, E'\\n'), '') FROM app.complaint_ticket_message m");
  expect(isiApp.includes(PENANDA), "teks pesan keluhan tersimpan polos").toBe(false);
});
