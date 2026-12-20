// US-1903 AC1, AC3 (TD-633) sisi Back Office: Verifikator membuat perusahaan dari formulir "Buat perusahaan" beserta
// dokumen NIB, NPWP, dan bukti kewenangan HR pertama (ketiganya wajib); validasi di layar menahan formulir yang belum
// lengkap; perusahaan langsung Aktif dengan tiga dokumen tersimpan, dibuat admin, dan audit E-10 memuat pelaku
// Verifikator tanpa NIB/NPWP/email. Sub-peran lain (Keuangan) tidak mendapat slot unggah (403); permintaan tanpa
// dokumen ditolak 422 tanpa perusahaan. Sisi HR (aktivasi, profil memuat tiga dokumen, NIB ganda) ada di AD-1
// `korporat-profil.spec.ts`.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-buat-perusahaan.spec.ts` (stack sekali pakai;
// KEPUTUSAN-816/820), bukan oleh vitest atau scripts/verify.sh. Mode serial. Data sintetis (domain `uji.invalid`,
// NIB/NPWP acak, PNG sintetis). Cuplikan desktop 1440 dan ponsel 390 hanya bila E2E_CUPLIKAN_US1903 diisi.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import { dataPerusahaan, jeda, masuk, pngSintetis } from "./lib/alur.ts";
import { sqlAudit, tungguRelayAudit } from "./lib/audit.ts";
import { bff, rc } from "./lib/bff.ts";
import { buatAdmin, sql } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";

test.describe.configure({ mode: "serial" });

const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;

const konteks: BrowserContext[] = [];
let verifikator: Page;
let keuangan: Page;
let idVerifikator: string;

async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  // bypassCSP: unggah ke object storage uji http (TD-190) dan gaya font cuplikan.
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

/** Cuplikan halaman penuh di dua lebar (pola backoffice-status-perusahaan.spec.ts). */
async function foto(p: Page, nama: string): Promise<void> {
  const dir = process.env["E2E_CUPLIKAN_US1903"];
  if (dir === undefined || dir === "") return;
  await p.addStyleTag({ content: ':root{--f-sans:"Liberation Sans",Arial,sans-serif !important}' }).catch(() => undefined);
  await p.evaluate(() => document.fonts.ready);
  for (const l of LEBAR) {
    await p.setViewportSize({ width: l.width, height: l.height });
    await jeda(500);
    await p.screenshot({ path: `${dir}/${nama}-${l.label}.png`, fullPage: true });
  }
  await p.setViewportSize({ width: 1440, height: 900 });
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(600_000);
  const v = await buatAdmin("verifikator-buat", ["verifier"]);
  idVerifikator = v.accountId;
  verifikator = await konteksBaru(browser, true);
  await masuk(verifikator, E2E.backoffice(), v.akun);
  const k = await buatAdmin("keuangan-buat", ["finance"]);
  keuangan = await konteksBaru(browser);
  await masuk(keuangan, E2E.backoffice(), k.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("BP-1: Verifikator membuat perusahaan beserta tiga dokumen; formulir belum lengkap ditahan per isian; perusahaan Aktif, dibuat admin, tiga dokumen tersimpan, E-10 pelaku Verifikator tanpa data perusahaan (US-1903 AC1, AC3)", async () => {
  const d = dataPerusahaan("B");
  await verifikator.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await verifikator.getByRole("button", { name: "Buat perusahaan" }).click();
  const form = verifikator.getByRole("form", { name: "Buat perusahaan" });
  await expect(form.getByRole("group", { name: "Dokumen perusahaan" })).toBeVisible();
  await foto(verifikator, "10-buat-perusahaan-kosong");

  // Belum lengkap: NIB salah format, dokumen NPWP dan bukti kewenangan belum dilampirkan.
  await form.getByLabel("Nama badan usaha").fill(d.namaBadan);
  await form.getByLabel("NIB", { exact: true }).fill("12 34");
  await form.getByLabel("Dokumen NIB").setInputFiles({ name: "nib.png", mimeType: "image/png", buffer: pngSintetis(201) });
  await form.getByRole("button", { name: "Buat perusahaan" }).click();
  await expect(form.getByText("NIB harus tepat 13 angka.")).toBeVisible();
  await expect(form.getByText("Dokumen NPWP wajib dilampirkan.")).toBeVisible();
  await expect(form.getByText("Bukti kewenangan HR pertama wajib dilampirkan.")).toBeVisible();
  await expect(form.getByLabel("Dokumen NPWP")).toHaveAttribute("aria-invalid", "true");
  expect(sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.corporate_client WHERE legal_name = :'n'", { n: d.namaBadan })).toBe("0");
  await foto(verifikator, "11-buat-perusahaan-galat");

  // Lengkap.
  await form.getByLabel("NIB", { exact: true }).fill(d.nib);
  await form.getByLabel("NPWP", { exact: true }).fill(d.npwp);
  await form.getByLabel("Alamat kantor").fill(d.alamat);
  await form.getByLabel("Telepon kantor").fill(d.telepon);
  await form.getByLabel("Email HR pertama").fill(d.emailHr);
  await form.getByLabel("Dokumen NPWP").setInputFiles({ name: "npwp.png", mimeType: "image/png", buffer: pngSintetis(202) });
  await form.getByLabel("Bukti kewenangan HR pertama").setInputFiles({ name: "surat-kuasa.png", mimeType: "image/png", buffer: pngSintetis(203) });
  // Isian unggah bergaya (TD-821): nama berkas terpilih tampil, tombol berbahasa Indonesia.
  await expect(form.getByText("surat-kuasa.png", { exact: true })).toBeVisible();
  await expect(form.locator(".rs-file__tombol", { hasText: "Ganti berkas" })).toHaveCount(3);
  await foto(verifikator, "12-buat-perusahaan-lengkap");
  await form.getByRole("button", { name: "Buat perusahaan" }).click();
  await expect(
    verifikator.getByText("Perusahaan dibuat dan berstatus Aktif. Undangan aktivasi untuk HR pertama sedang diproses."),
  ).toBeVisible();
  await foto(verifikator, "13-buat-perusahaan-berhasil");

  const id = sql(E2E.dbSuperuser(), "SELECT id FROM app.corporate_client WHERE nib = :'nib' AND deleted_at IS NULL", { nib: d.nib });
  expect(sql(E2E.dbSuperuser(), "SELECT status || '/' || origin FROM app.corporate_client WHERE id = :'id'", { id })).toBe("active/created_by_admin");
  expect(
    sql(
      E2E.dbSuperuser(),
      "SELECT string_agg(d.document_kind || ':' || (d.created_by = :'v')::text || ':' || (f.owner_account_id = :'v')::text, ',' ORDER BY d.document_kind) FROM app.corporate_client_document d JOIN app.stored_file f ON f.id = d.stored_file_id WHERE d.corporate_client_id = :'id' AND d.deleted_at IS NULL",
      { id, v: idVerifikator },
    ),
  ).toBe("authority_proof:true:true,nib:true:true,npwp:true:true");

  // Detail Verifikator memuat ketiga jenis dokumen (dibaca lewat BFF yang sama dengan layar).
  const detail = await bff(verifikator, "GET", `/backoffice/v1/corporate-verifications/${id}`);
  expect(detail.status, detail.teks).toBe(200);
  const isi = JSON.parse(detail.teks) as { data: { documents: string[]; origin: string; status: string } };
  expect([...isi.data.documents].sort()).toEqual(["authority_proof", "nib", "npwp"]);
  expect(isi.data.origin).toBe("created_by_admin");
  expect(isi.data.status).toBe("active");

  // AC3 + audit dokumen: pelaku Verifikator, tenant perusahaan, tanpa NIB/NPWP/email/nama berkas.
  await tungguRelayAudit();
  expect(
    sqlAudit(
      "SELECT string_agg(action_name, ',' ORDER BY action_name) FROM audit.audit_event WHERE tenant_id = :'t' AND event_code = 'e_10' AND actor_account_id = :'v' AND outcome = 'success'",
      { t: id, v: idVerifikator },
    ),
  ).toBe(
    "corporate_admin_account_invited,corporate_client_created_by_admin,corporate_document_uploaded,corporate_document_uploaded,corporate_document_uploaded",
  );
  const isiAudit = sqlAudit(
    "SELECT coalesce(string_agg((to_jsonb(e) - 'prev_hash' - 'event_hash')::text, E'\\n'), '') FROM audit.audit_event e WHERE tenant_id = :'t'",
    { t: id },
  );
  for (const s of [d.nib, d.npwp, d.emailHr, "surat-kuasa.png", "npwp.png"]) expect(isiAudit.includes(s)).toBe(false);
  expect(isiAudit).toContain('"origin": "created_by_admin"');
});

test("BP-2: negatif: Keuangan tidak mendapat slot unggah dokumen perusahaan (403) dan tidak dapat membuat perusahaan; Verifikator tanpa dokumen ditolak 422 tanpa perusahaan (US-1903 AC1)", async () => {
  const slot = await bff(keuangan, "POST", "/backoffice/v1/corporate-client-document-upload-slots", { content_type: "image/png", size_bytes: 100 });
  expect(slot.status, slot.teks).toBe(403);
  expect(rc(slot.teks)).toBe(RC.tidakDiizinkan);
  const d = dataPerusahaan("C");
  const isian = { legal_name: d.namaBadan, nib: d.nib, npwp: d.npwp, office_address: d.alamat, office_phone: d.telepon, hr_email: d.emailHr };
  const buatKeuangan = await bff(keuangan, "POST", "/backoffice/v1/corporate-clients", isian);
  expect(buatKeuangan.status, buatKeuangan.teks).toBe(403);
  const tanpaDokumen = await bff(verifikator, "POST", "/backoffice/v1/corporate-clients", isian);
  expect(tanpaDokumen.status, tanpaDokumen.teks).toBe(422);
  const slotAcak = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
  const slotAsing = await bff(verifikator, "POST", "/backoffice/v1/corporate-clients", {
    ...isian,
    documents: { nib: slotAcak, npwp: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c", authority_proof: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d" },
  });
  expect(slotAsing.status, slotAsing.teks).toBe(422);
  expect(slotAsing.teks).toContain("documents.nib");
  expect(sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.corporate_client WHERE nib = :'nib'", { nib: d.nib })).toBe("0");
});
