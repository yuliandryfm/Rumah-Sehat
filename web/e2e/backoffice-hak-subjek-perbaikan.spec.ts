// US-1603 AC5 (perbaikan data dari Back Office), BR-106/BR-111: uji ujung ke ujung di peramban sungguhan. Pasien
// diperankan test lewat API pasien (aplikasi mobile ada di repositori terpisah, CR-019; lib/pasien.ts); Petugas PDP
// memakai layar Back Office dengan backend, relay audit, dan database audit sungguhan.
//
//   HSP-1  Permintaan perbaikan yang sedang Diproses: Petugas PDP membuka data diri subjek (tercatat E-05), memperbaiki
//          nama lengkap dan jenis kelamin setelah konfirmasi, lalu menyelesaikan permintaan dengan tanggapan. Pasien
//          melihat data barunya lewat API pasien. E-10 `profile_corrected` dan E-13
//          `data_subject_request_correction_applied` tercatat tanpa nilai nama. NEGATIF: isian tidak sah ditandai di
//          layar tanpa efek; setelah Selesai panel hilang dan API menolak perbaikan (409); Super Admin ditolak API (403).
//          Status identitas "Disetujui" yang kembali ke "Menunggu verifikasi" diuji di test Rust
//          (`privacy_dsr_correction.rs`), karena persetujuan identitas di E2E butuh unggahan dokumen dan Verifikator.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-hak-subjek-perbaikan.spec.ts` (stack sekali pakai;
// KEPUTUSAN-816, KEPUTUSAN-820), bukan oleh vitest atau scripts/verify.sh. Mode serial. Data sintetis. Cuplikan layar
// opsional: E2E_CUPLIKAN=<direktori lokal>.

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
const PENANDA = randomUUID().slice(0, 8);
/** Nama baru sintetis; huruf saja (aturan nama), unik per run lewat akhiran huruf dari penanda. */
const NAMA_BARU = `Sari Pasien Sintetika ${PENANDA.replace(/[^a-f]/g, "x")}`;
const TANGGAPAN = "Nama lengkap dan jenis kelamin Anda sudah kami perbaiki sesuai permintaan. Silakan periksa di menu Profil.";

let pasien: PasienAktif;
let penerima = "";
let pPdp: Page;
let pSuper: Page;
let pdpId = "";

async function halamanBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: { width: 1440, height: 900 } });
  konteks.push(k);
  return k.newPage();
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(600_000);
  const [pdp, superAdmin] = [await buatAdmin("pdp-perbaikan", ["privacy_officer"]), await buatAdmin("super-perbaikan", ["super_admin"])];
  pdpId = pdp.accountId;
  pPdp = await halamanBaru(browser);
  await masuk(pPdp, E2E.backoffice(), pdp.akun);
  pSuper = await halamanBaru(browser);
  await masuk(pSuper, E2E.backoffice(), superAdmin.akun);
  // Pasien terakhir: token-nya dipakai mengajukan permintaan yang wajib autentikasi ulang dalam 5 menit (US-1602 AC1).
  const pPasien = await halamanBaru(browser);
  pasien = await pasienAktif(pPasien, "pasien-perbaikan", "Sari Pasien Sintetis");
  penerima = sql(
    E2E.dbSuperuser(),
    `SELECT cr.id::text FROM app.care_recipient cr JOIN app.patient p ON p.id = cr.patient_id
      WHERE p.account_id = :'akun' AND cr.is_account_owner AND cr.deleted_at IS NULL`,
    { akun: pasien.accountId },
  );
  expect(penerima).toMatch(/^[0-9a-f-]{36}$/);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

interface Profil {
  full_name: string;
  sex: string;
  identity_status: string;
}

async function profilPasien(): Promise<Profil> {
  const r = await apiPasien("GET", "/patient/v1/profile", pasien.token.access);
  expect(r.status, r.teks).toBe(200);
  return (JSON.parse(r.teks) as { data: Profil }).data;
}

test("HSP-1: Petugas PDP memperbaiki data diri subjek permintaan perbaikan dan pasien melihat hasilnya (AC5)", async () => {
  test.setTimeout(300_000);
  const r = await apiPasien("POST", "/patient/v1/data-subject-requests", pasien.token.access, {
    request_type: "rectification",
    care_recipient_id: penerima,
    detail: "Nama lengkap saya salah eja dan jenis kelamin tercatat keliru. Mohon diperbaiki (data sintetis).",
  });
  expect(r.status, r.teks).toBe(201);
  const req = (JSON.parse(r.teks) as { data: { request_id: string; request_number: string } }).data;
  const awal = await profilPasien();
  expect(awal.full_name).toBe("Sari Pasien Sintetis");

  await pPdp.goto(`${E2E.backoffice()}/hak-subjek/${req.request_id}`);
  await expect(pPdp.getByRole("heading", { level: 1, name: `Permintaan ${req.request_number}` })).toBeVisible();
  // Belum Diproses: panel perbaikan belum ada.
  await expect(pPdp.getByRole("heading", { name: "Perbaikan data diri subjek" })).toHaveCount(0);
  await pPdp.getByRole("button", { name: "Mulai proses" }).click();
  await expect(pPdp.getByText(/berstatus Diproses/)).toBeVisible();
  const panel = pPdp.getByRole("region", { name: "Perbaikan data diri subjek" });
  await expect(panel).toContainText("Pembukaan data diri tercatat di audit trail");
  await expect(pPdp.getByText(/Perbaiki nama lengkap, tanggal lahir, atau jenis kelamin subjek di panel/)).toBeVisible();
  await cuplik(pPdp, "hak-subjek-perbaikan-tertutup");

  await panel.getByRole("button", { name: "Buka data diri subjek" }).click();
  const nama = panel.getByLabel("Nama lengkap");
  await expect(nama).toHaveValue("Sari Pasien Sintetis");
  await expect(panel).toContainText("Belum diunggah");
  await expect(panel.getByRole("button", { name: "Simpan perbaikan" })).toBeDisabled();
  await cuplik(pPdp, "hak-subjek-perbaikan-terbuka");

  // NEGATIF: nama dengan angka ditolak server, ditandai di isiannya, data tidak berubah.
  await nama.fill("Sari 2");
  await panel.getByRole("button", { name: "Simpan perbaikan" }).click();
  await pPdp.getByRole("alertdialog").getByRole("button", { name: "Simpan perbaikan" }).click();
  await expect(panel.getByText(/hanya boleh berisi huruf/).first()).toBeVisible();
  expect((await profilPasien()).full_name).toBe("Sari Pasien Sintetis");
  await cuplik(pPdp, "hak-subjek-perbaikan-galat");

  await nama.fill(NAMA_BARU);
  await expect(panel.getByText("Tersimpan: Sari Pasien Sintetis")).toBeVisible();
  const kelaminAwal = awal.sex === "female" ? "Perempuan" : "Laki-laki";
  const kelaminBaru = awal.sex === "female" ? "Laki-laki" : "Perempuan";
  await expect(panel.getByRole("radio", { name: kelaminAwal })).toBeChecked();
  await panel.getByRole("radio", { name: kelaminBaru }).check();
  await panel.getByRole("button", { name: "Simpan perbaikan" }).click();
  const dialog = pPdp.getByRole("alertdialog");
  await expect(dialog).toContainText("Yang berubah: nama lengkap dan jenis kelamin.");
  await cuplik(pPdp, "hak-subjek-perbaikan-konfirmasi");
  await dialog.getByRole("button", { name: "Simpan perbaikan" }).click();
  await expect(panel.getByText(/Perbaikan tersimpan: nama lengkap dan jenis kelamin\./)).toBeVisible();
  await expect(nama).toHaveValue(NAMA_BARU);
  await cuplik(pPdp, "hak-subjek-perbaikan-tersimpan");
  const sesudah = await profilPasien();
  expect(sesudah.full_name).toBe(NAMA_BARU);
  expect(sesudah.sex).not.toBe(awal.sex);
  expect(sesudah.identity_status).toBe("not_uploaded");

  // NEGATIF: Super Admin tidak dapat membuka atau memperbaiki (403).
  const jalur = `/backoffice/v1/data-subject-requests/${req.request_id}/subject-profile`;
  expect((await bff(pSuper, "GET", jalur)).status).toBe(403);
  expect((await bff(pSuper, "PUT", jalur, { full_name: "Nama Lain", birth_date: "1990-01-01", sex: "male" })).status).toBe(403);

  // Selesaikan dengan tanggapan; panel hilang dan API menolak perbaikan berikutnya.
  await pPdp.getByRole("radio", { name: "Selesai" }).check();
  await pPdp.getByLabel("Tanggapan kepada pasien").fill(TANGGAPAN);
  await pPdp.getByRole("button", { name: "Selesaikan dan kirim tanggapan" }).click();
  await pPdp.getByRole("alertdialog").getByRole("button", { name: "Selesaikan permintaan" }).click();
  await expect(pPdp.getByText("Permintaan Selesai. Tanggapan tampil di aplikasi pasien.")).toBeVisible();
  await expect(pPdp.getByRole("heading", { name: "Perbaikan data diri subjek" })).toHaveCount(0);
  const ulang = await bff(pPdp, "PUT", jalur, { full_name: "Sari Pasien Sintetis", birth_date: "1990-01-01", sex: awal.sex });
  expect(ulang.status).toBe(409);
  expect((await profilPasien()).full_name).toBe(NAMA_BARU);

  await tungguRelayAudit();
  const n = (kode: string, aksi: string, objek: string, id: string): number =>
    Number(
      sqlAudit(
        `SELECT count(*) FROM audit.audit_event WHERE event_code = :'kode' AND action_name = :'aksi'
            AND object_type = :'objek' AND object_id = :'id' AND actor_account_id = :'aktor' AND outcome = 'success'`,
        { kode, aksi, objek, id, aktor: pdpId },
      ),
    );
  expect(n("e_05", "data_subject_profile_opened", "data_subject_request", req.request_id)).toBe(1);
  expect(n("e_13", "data_subject_request_correction_applied", "data_subject_request", req.request_id)).toBe(1);
  expect(n("e_10", "profile_corrected", "care_recipient_profile", penerima)).toBe(1);
  const isiAudit = sqlAudit("SELECT coalesce(string_agg(row_to_json(e)::text, E'\\n'), '') FROM audit.audit_event e");
  expect(isiAudit.includes("Sintetika"), "nama baru muncul di audit").toBe(false);
});
