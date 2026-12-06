import { RC } from "@rs/api-client";
import { amplop, amplopGalat } from "@rs/api-client/testing";
import { describe, expect, test, vi } from "vitest";
import { PESAN_TERHUBUNG_BANTUAN, buatKlienBantuan, galatAjukan } from "./klien.ts";
import { ALASAN, ISIAN_BANTUAN_KOSONG, badanBantuan, periksaBantuan, type IsianBantuan } from "./model.ts";

const ISIAN: IsianBantuan = {
  email: " hr@perusahaan.example ",
  requester_name: " Nama HR Sintetis ",
  reason_code: "lost_number",
  note: "",
};
const PESAN_SERAGAM = "Pesan seragam dari server";
const BASIS = "https://member.contoh.test";

// trace: ADR-032 7.3 Pengajuan (isian email, nama, alasan, keterangan; tanpa kode/password/nomor baru)
describe("model formulir bantuan akses (A32-T15 P3)", () => {
  test("isian sah lolos; label alasan dari ADR dan kontrak", () => {
    expect(periksaBantuan(ISIAN)).toEqual({});
    expect(ALASAN.map((a) => [a.kode, a.label])).toEqual([
      ["lost_number", "Nomor WhatsApp hilang"],
      ["changed_number", "Ganti nomor WhatsApp"],
      ["other", "Lainnya"],
    ]);
  });

  test("negatif: wajib, format email, batas panjang dihitung per karakter seperti server", () => {
    expect(Object.keys(periksaBantuan(ISIAN_BANTUAN_KOSONG))).toEqual(["email", "requester_name", "reason_code"]);
    expect(periksaBantuan({ ...ISIAN, email: "bukan-email" }).email).toMatch(/Format email/);
    expect(periksaBantuan({ ...ISIAN, email: "a@b." }).email).toMatch(/Format email/);
    expect(periksaBantuan({ ...ISIAN, email: `${"a".repeat(245)}@contoh.id` }).email).toMatch(/paling banyak 254/);
    expect(periksaBantuan({ ...ISIAN, requester_name: "a".repeat(121) }).requester_name).toMatch(/paling banyak 120/);
    // 120 emoji = 120 karakter (240 unit UTF-16): sah, sama dengan `chars().count()` server.
    expect(periksaBantuan({ ...ISIAN, requester_name: "😀".repeat(120) })).toEqual({});
    expect(periksaBantuan({ ...ISIAN, note: "😀".repeat(500) })).toEqual({});
    expect(periksaBantuan({ ...ISIAN, note: "a".repeat(501) }).note).toMatch(/paling banyak 500/);
  });

  test("negatif: badan permintaan hanya empat kunci kontrak, di-trim, keterangan kosong = null; tanpa kode/password/nomor", () => {
    const b = badanBantuan(ISIAN);
    expect(Object.keys(b).sort()).toEqual(["email", "note", "reason_code", "requester_name"]);
    expect(b).toEqual({ email: "hr@perusahaan.example", requester_name: "Nama HR Sintetis", reason_code: "lost_number", note: null });
    expect(badanBantuan({ ...ISIAN, note: "  Ponsel hilang  " }).note).toBe("Ponsel hilang");
    expect(JSON.stringify(b)).not.toMatch(/password|otp|phone|"code"/i);
  });
});

describe("galat pengajuan (rancangan §3.1)", () => {
  test.each([
    [404, amplopGalat(RC.tidakDitemukan), "Layanan pemulihan akses belum tersedia."],
    [404, "<!DOCTYPE html><title>404</title>", "Layanan pemulihan akses belum tersedia."],
    [429, {}, "Terlalu banyak permintaan. Coba lagi beberapa saat lagi."],
    [503, {}, "Layanan sedang tidak dapat memproses permintaan. Coba lagi nanti."],
    [400, {}, "Permintaan belum terkirim. Isian Anda masih ada; coba lagi."],
    [413, {}, "Permintaan belum terkirim. Isian Anda masih ada; coba lagi."],
    [415, {}, "Permintaan belum terkirim. Isian Anda masih ada; coba lagi."],
    [500, { metadata: { message: "<b>rincian internal</b>" } }, "Permintaan belum terkirim. Isian Anda masih ada; coba lagi."],
  ])("status %s → pesan tetap dari kode, bukan isi respons mentah", (status, badan, pesan) => {
    expect(galatAjukan(status, badan)).toEqual({ ok: false, status, pesan, isian: {} });
  });

  test("422 → pesan per isian dari errors[]", () => {
    const g = galatAjukan(422, amplopGalat(RC.dataTidakValid, [{ field: "email", code: "invalid", message: "Email harus berupa alamat email yang sah" }]));
    expect(g.isian).toEqual({ email: "Email harus berupa alamat email yang sah" });
    expect(g.pesan).toBe("Ada isian yang perlu diperbaiki.");
  });
});

describe("klien bantuan akses publik: langsung ke API publik di asal yang sama, bukan BFF", () => {
  const tangkap = (status: number, badan: string, tipe = "application/json") => {
    const permintaan: Request[] = [];
    const f = ((r: Request) => {
      permintaan.push(r);
      return Promise.resolve(new Response(badan, { status, headers: { "content-type": tipe } }));
    }) as typeof fetch;
    return { permintaan, f };
  };

  test("202: POST ke path publik, tanpa cookie, tanpa header CSRF, tanpa /bff, badan empat kunci; pesan server diteruskan", async () => {
    const { permintaan, f } = tangkap(202, JSON.stringify(amplop({ status: "processing", message: PESAN_SERAGAM })));
    const h = await buatKlienBantuan({ basis: BASIS, fetch: f }).ajukan(ISIAN);
    expect(h).toEqual({ ok: true, data: { message: PESAN_SERAGAM } });
    expect(permintaan.map((r) => `${r.method} ${r.url}`)).toEqual([`POST ${BASIS}/v1/public/corporate-access-recovery-requests`]);
    const r = permintaan[0];
    expect(r?.credentials).toBe("omit");
    expect(r?.headers.get("x-csrf-token")).toBeNull();
    expect(r?.headers.get("cookie")).toBeNull();
    expect(JSON.parse((await r?.text()) ?? "{}")).toEqual({ email: "hr@perusahaan.example", requester_name: "Nama HR Sintetis", reason_code: "lost_number", note: null });
  });

  test("negatif: 404 bukan envelope (rute Caddy belum terpasang, jatuh ke Next.js) → belum tersedia", async () => {
    const { f } = tangkap(404, "<!DOCTYPE html><html><body>404</body></html>", "text/html");
    const h = await buatKlienBantuan({ basis: BASIS, fetch: f }).ajukan(ISIAN);
    expect(h).toMatchObject({ ok: false, status: 404, pesan: "Layanan pemulihan akses belum tersedia." });
  });

  test("negatif: 404 3001 (flag mati) → belum tersedia", async () => {
    const { f } = tangkap(404, JSON.stringify(amplopGalat(RC.tidakDitemukan)));
    expect(await buatKlienBantuan({ basis: BASIS, fetch: f }).ajukan(ISIAN)).toMatchObject({ ok: false, status: 404, pesan: "Layanan pemulihan akses belum tersedia." });
  });

  test("negatif: gagal jaringan atau batas waktu → status 0, pesan belum terkirim", async () => {
    const tolak = (() => Promise.reject(new TypeError("fetch failed"))) as typeof fetch;
    expect(await buatKlienBantuan({ basis: BASIS, fetch: tolak }).ajukan(ISIAN)).toEqual({ ok: false, status: 0, pesan: PESAN_TERHUBUNG_BANTUAN, isian: {} });
    // Batas waktu dibuat deterministik: `AbortSignal.timeout` ditiru sehingga tidak ada timer nyata dan tidak ada
    // jendela GC/beban runner (CI run 47533753805, 47581770250). Asersi: klien memang memasang sinyal batas waktu
    // sebesar `batasMs`, dan batal karena TimeoutError berujung status 0 dengan pesan "belum terkirim".
    const pengendali = new AbortController();
    const spyTimeout = vi.spyOn(AbortSignal, "timeout").mockImplementation(() => pengendali.signal);
    try {
      const lambat = ((r: Request) =>
        new Promise<Response>((_ok, gagal) => {
          const tolakBatas = () => {
            gagal(r.signal.reason instanceof Error ? r.signal.reason : new Error("batas waktu"));
          };
          r.signal.addEventListener("abort", tolakBatas, { once: true });
          // Sinyal Request mengikuti sinyal masukan secara sinkron; abort di sini merambat tanpa timer.
          pengendali.abort(new DOMException("The operation was aborted due to timeout", "TimeoutError"));
          if (r.signal.aborted) tolakBatas();
        })) as typeof fetch;
      const h = await buatKlienBantuan({ basis: BASIS, fetch: lambat, batasMs: 5 }).ajukan(ISIAN);
      expect(h).toEqual({ ok: false, status: 0, pesan: PESAN_TERHUBUNG_BANTUAN, isian: {} });
      expect(spyTimeout).toHaveBeenCalledTimes(1);
      expect(spyTimeout).toHaveBeenCalledWith(5);
    } finally {
      spyTimeout.mockRestore();
    }
  });
});
