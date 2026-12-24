import { RC } from "@rs/api-client";
import { amplopDaftar, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import * as halamanAntrean from "../../app/(terautentikasi)/keluhan/page.tsx";
import * as halamanTiket from "../../app/(terautentikasi)/keluhan/[id]/page.tsx";
import { buatKlienKeluhan, galat, type KlienKeluhan } from "../../lib/keluhan/klien.ts";
import { formatWib, statusTujuan, uuidSah, type DetailKeluhan as Detail, type ItemKeluhan } from "../../lib/keluhan/model.ts";
import { AntreanKeluhan } from "./AntreanKeluhan.tsx";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";
import { DetailKeluhan } from "./DetailKeluhan.tsx";

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const PARTNER = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d";
const TEKS_KLINIS = "Saya diabetes dan alergi penisilin (data sintetis)";

const item = (o: Partial<ItemKeluhan> = {}): ItemKeluhan => ({
  ticket_id: ID,
  ticket_number: "TK-270301-2HQ8WN",
  category: "payment",
  status: "new",
  created_at: "2027-03-01T01:01:00Z",
  status_changed_at: "2027-03-01T01:01:00Z",
  ...o,
});

const detail = (o: Partial<Detail> = {}): Detail => ({
  ...item(),
  patient_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c",
  related_order: null,
  messages: [
    {
      message_id: "m1",
      author_type: "patient",
      visible_to_partner: false,
      body: TEKS_KLINIS,
      created_at: "2027-03-01T01:01:00Z",
      photo_ids: [],
    },
  ],
  forwards: [],
  status_history: [
    { version: 1, from_status: null, to_status: "new", actor_type: "patient", created_at: "2027-03-01T01:01:00Z" },
  ],
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, badan: unknown = {}) => Promise.resolve(galat(status, badan));

function klienUji(o: Partial<KlienKeluhan> = {}): KlienKeluhan {
  return {
    antrean: () => ok({ items: [item()], hasMore: false, nextCursor: null }),
    detail: () => ok(detail()),
    ubahStatus: () => ok({ ticket_id: ID, status: "in_progress" as const }),
    balas: () => ok({ message_id: "m2" }),
    teruskan: () => ok({ message_id: "m3" }),
    catatTanggapan: () => ok({ message_id: "m4" }),
    ...o,
  };
}

const konsol = { log: vi.spyOn(console, "log"), warn: vi.spyOn(console, "warn"), error: vi.spyOn(console, "error"), info: vi.spyOn(console, "info") };
beforeEach(() => {
  for (const s of Object.values(konsol)) s.mockImplementation(() => undefined);
});
afterEach(() => {
  cleanup();
  for (const s of Object.values(konsol)) s.mockReset();
});

describe("antrean", () => {
  // trace: TD-1542 (antrean keluhan di ponsel 390 px, pola tabel ringkas KEPUTUSAN-2621)
  test("ponsel: Nomor tiket, Status, dan Aksi tetap; kategori dan waktu berlabel di bawah nomor tiket", async () => {
    render(<AntreanKeluhan csrfToken="csrf" klien={klienUji()} />);
    await screen.findByText("TK-270301-2HQ8WN");
    periksaTabelRingkas(screen.getByRole("table", { name: "Antrean keluhan pasien" }), {
      tetap: ["Nomor tiket", "Status", "Aksi"],
      sembunyi: ["Kategori", "Di status ini sejak (WIB)", "Dibuat (WIB)"],
      label: ["Kategori", "Di status ini sejak", "Dibuat"],
    });
    expect(document.body.textContent).not.toContain("diabetes");
  });

  test("menampilkan nomor tiket, kategori, status, dan waktu WIB; isi keluhan tidak ada di daftar", async () => {
    render(<AntreanKeluhan csrfToken="csrf" klien={klienUji()} />);
    expect(await screen.findByText("TK-270301-2HQ8WN")).toBeTruthy();
    // Kategori di kolom desktop dan di ringkasan ponsel (TD-1542); hanya satu yang terlihat per ukuran layar.
    expect(screen.getAllByText("Pembayaran")).toHaveLength(2);
    expect(within(screen.getByRole("table")).getByText("Baru")).toBeTruthy();
    expect(screen.getAllByText(/1 Mar 2027, 08.01 WIB/).length).toBeGreaterThan(0);
    const tautan = screen.getByRole("link", { name: /Buka/ });
    expect(tautan.getAttribute("href")).toBe(`/keluhan/${ID}`);
    expect(document.body.textContent).not.toContain("diabetes");
  });

  test("filter status memanggil API dengan status; bawaan tanpa status", async () => {
    const antrean = vi.fn(() => ok({ items: [item()], hasMore: false, nextCursor: null }));
    render(<AntreanKeluhan csrfToken="csrf" klien={klienUji({ antrean })} />);
    await screen.findByText("TK-270301-2HQ8WN");
    expect(antrean).toHaveBeenLastCalledWith(undefined, undefined);
    fireEvent.change(screen.getByLabelText("Status"), { target: { value: "awaiting_patient" } });
    await waitFor(() => { expect(antrean).toHaveBeenLastCalledWith("awaiting_patient", undefined); });
  });

  test("antrean kosong dan muat lebih banyak", async () => {
    const kosong = render(<AntreanKeluhan csrfToken="csrf" klien={klienUji({ antrean: () => ok({ items: [], hasMore: false, nextCursor: null }) })} />);
    expect(await screen.findByText("Antrean kosong")).toBeTruthy();
    kosong.unmount();
    const antrean = vi
      .fn()
      .mockImplementationOnce(() => ok({ items: [item()], hasMore: true, nextCursor: "c1" }))
      .mockImplementationOnce(() => ok({ items: [item({ ticket_id: "x2", ticket_number: "TK-270301-ZZZZZZ" })], hasMore: false, nextCursor: null }));
    render(<AntreanKeluhan csrfToken="csrf" klien={klienUji({ antrean })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Muat lebih banyak" }));
    expect(await screen.findByText("TK-270301-ZZZZZZ")).toBeTruthy();
    expect(antrean).toHaveBeenLastCalledWith(undefined, "c1");
  });

  test("jawaban yang datang terlambat tidak menimpa daftar (penjaga urutan)", async () => {
    let selesaiLama: (v: Awaited<ReturnType<KlienKeluhan["antrean"]>>) => void = () => undefined;
    const lama = new Promise<Awaited<ReturnType<KlienKeluhan["antrean"]>>>((r) => { selesaiLama = r; });
    const antrean = vi
      .fn()
      .mockImplementationOnce(() => lama)
      .mockImplementation(() => ok({ items: [item({ ticket_number: "TK-270301-BARUUU", status: "awaiting_patient" })], hasMore: false, nextCursor: null }));
    render(<AntreanKeluhan csrfToken="csrf" klien={klienUji({ antrean })} />);
    // Filter berganti sebelum jawaban pertama (filter bawaan) tiba.
    fireEvent.change(screen.getByLabelText("Status"), { target: { value: "awaiting_patient" } });
    expect(await screen.findByText("TK-270301-BARUUU")).toBeTruthy();
    // Jawaban lama tiba terakhir: harus dibuang.
    selesaiLama({ ok: true, data: { items: [item({ ticket_number: "TK-270301-LAMAAA" })], hasMore: false, nextCursor: null } });
    await Promise.resolve();
    await Promise.resolve();
    expect(screen.queryByText("TK-270301-LAMAAA")).toBeNull();
    expect(screen.getByText("TK-270301-BARUUU")).toBeTruthy();
  });

  test("403 menampilkan layar tanpa akses tanpa data; galat lain menampilkan pesan dari kode", async () => {
    const t = render(<AntreanKeluhan csrfToken="csrf" klien={klienUji({ antrean: () => gagal(403) })} />);
    expect(await screen.findByText("Tidak ada akses")).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
    t.unmount();
    render(<AntreanKeluhan csrfToken="csrf" klien={klienUji({ antrean: () => gagal(503) })} />);
    expect(await screen.findByText(/Layanan sedang tidak tersedia/)).toBeTruthy();
  });
});

describe("detail tiket", () => {
  test("menampilkan percakapan, riwayat status, dan penanda pesan terlihat rekanan; ID pasien tanpa nama", async () => {
    const d = detail({
      status: "in_progress",
      forwards: [{ partner_id: PARTNER, forwarded_at: "2027-03-01T02:00:00Z" }],
      messages: [
        ...detail().messages,
        { message_id: "m2", author_type: "rs_admin", visible_to_partner: true, body: "Mohon konfirmasi transaksi.", created_at: "2027-03-01T02:00:00Z", photo_ids: [] },
        { message_id: "m3", author_type: "partner_response_record", visible_to_partner: true, body: null, created_at: "2027-03-01T03:00:00Z", photo_ids: [] },
      ],
    });
    render(<DetailKeluhan csrfToken="csrf" ticketId={ID} klien={klienUji({ detail: () => ok(d) })} />);
    expect(await screen.findByRole("heading", { name: /TK-270301-2HQ8WN/ })).toBeTruthy();
    expect(screen.getByText(TEKS_KLINIS)).toBeTruthy();
    expect(screen.getAllByText("Terlihat rekanan")).toHaveLength(2);
    expect(screen.getByText(/isi sudah dimusnahkan/)).toBeTruthy();
    expect(screen.getByText(new RegExp(`Diteruskan ke rekanan ${PARTNER}`))).toBeTruthy();
    expect(screen.getByRole("table", { name: "Riwayat status tiket" })).toBeTruthy();
  });

  test("tombol status mengikuti tabel transisi; tiket Selesai tanpa tombol dan tanpa formulir", async () => {
    expect(statusTujuan("new")).toEqual(["in_progress", "awaiting_patient", "closed"]);
    expect(statusTujuan("in_progress")).toEqual(["awaiting_patient", "closed"]);
    expect(statusTujuan("awaiting_patient")).toEqual(["in_progress", "closed"]);
    expect(statusTujuan("closed")).toEqual([]);
    render(<DetailKeluhan csrfToken="csrf" ticketId={ID} klien={klienUji({ detail: () => ok(detail({ status: "closed" })) })} />);
    expect(await screen.findByText(/dibuka kembali otomatis/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Kirim balasan" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Teruskan" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Diproses" })).toBeNull();
  });

  test("ubah status memanggil API lalu memuat ulang tiket", async () => {
    const ubahStatus = vi.fn(() => ok({ ticket_id: ID, status: "in_progress" as const }));
    const muat = vi
      .fn()
      .mockImplementationOnce(() => ok(detail()))
      .mockImplementation(() => ok(detail({ status: "in_progress" })));
    render(<DetailKeluhan csrfToken="csrf" ticketId={ID} klien={klienUji({ ubahStatus, detail: muat })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Diproses" }));
    expect(await screen.findByText("Status diubah menjadi Diproses.")).toBeTruthy();
    expect(ubahStatus).toHaveBeenCalledWith(ID, "in_progress");
    expect(muat).toHaveBeenCalledTimes(2);
  });

  test("konflik 409 menampilkan pesan dari kode dan memuat ulang", async () => {
    const muat = vi.fn(() => ok(detail()));
    render(
      <DetailKeluhan
        csrfToken="csrf"
        ticketId={ID}
        klien={klienUji({ detail: muat, ubahStatus: () => gagal(409, amplopGalat(RC.konflikStatus, undefined, "RAHASIA-TEKS-SERVER")) })}
      />,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Selesai" }));
    expect(await screen.findByText(/Tiket sudah Selesai, atau statusnya baru saja berubah/)).toBeTruthy();
    expect(document.body.textContent).not.toContain("RAHASIA-TEKS-SERVER");
    expect(muat).toHaveBeenCalledTimes(2);
  });

  test("balasan wajib diisi, lalu terkirim dan kolom dikosongkan", async () => {
    const balas = vi.fn(() => ok({ message_id: "m2" }));
    render(<DetailKeluhan csrfToken="csrf" ticketId={ID} klien={klienUji({ balas })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Kirim balasan" }));
    expect(await screen.findByText("Teks wajib diisi.")).toBeTruthy();
    expect(balas).not.toHaveBeenCalled();
    const kolom = screen.getByLabelText<HTMLTextAreaElement>("Balasan ke pasien");
    fireEvent.change(kolom, { target: { value: "Kami cek dulu ya." } });
    fireEvent.click(screen.getByRole("button", { name: "Kirim balasan" }));
    expect(await screen.findByText("Balasan terkirim ke pasien.")).toBeTruthy();
    expect(balas).toHaveBeenCalledWith(ID, "Kami cek dulu ya.");
    await waitFor(() => { expect(kolom.value).toBe(""); });
  });

  test("penerusan memvalidasi UUID dan catatan di sisi klien lalu mengirim", async () => {
    const teruskan = vi.fn(() => ok({ message_id: "m3" }));
    render(<DetailKeluhan csrfToken="csrf" ticketId={ID} klien={klienUji({ teruskan })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Teruskan" }));
    expect(await screen.findByText(/ID rekanan harus berupa UUID/)).toBeTruthy();
    expect(screen.getByText("Catatan untuk rekanan wajib diisi.")).toBeTruthy();
    expect(teruskan).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("ID rekanan"), { target: { value: PARTNER } });
    fireEvent.change(screen.getByLabelText("Catatan untuk rekanan"), { target: { value: "Mohon konfirmasi transaksi." } });
    fireEvent.click(screen.getByRole("button", { name: "Teruskan" }));
    expect(await screen.findByText("Tiket diteruskan ke rekanan.")).toBeTruthy();
    expect(teruskan).toHaveBeenCalledWith(ID, PARTNER, "Mohon konfirmasi transaksi.");
  });

  test("formulir penerusan memperingatkan agar catatan tanpa data klinis; penerusan nonaktif dijelaskan", async () => {
    render(
      <DetailKeluhan
        csrfToken="csrf"
        ticketId={ID}
        klien={klienUji({ teruskan: () => gagal(403, amplopGalat(RC.penerusanTiketNonaktif)) })}
      />,
    );
    expect(await screen.findByText("Jangan menulis data klinis pasien")).toBeTruthy();
    fireEvent.change(screen.getByLabelText("ID rekanan"), { target: { value: PARTNER } });
    fireEvent.change(screen.getByLabelText("Catatan untuk rekanan"), { target: { value: "Ringkasan." } });
    fireEvent.click(screen.getByRole("button", { name: "Teruskan" }));
    expect(await screen.findByText(/Penerusan tiket ke rekanan belum diaktifkan/)).toBeTruthy();
  });

  test("catatan tanggapan rekanan hanya muncul setelah tiket diteruskan", async () => {
    const t = render(<DetailKeluhan csrfToken="csrf" ticketId={ID} klien={klienUji()} />);
    await screen.findByRole("button", { name: "Teruskan" });
    expect(screen.queryByRole("button", { name: "Catat tanggapan" })).toBeNull();
    t.unmount();
    const catatTanggapan = vi.fn(() => ok({ message_id: "m4" }));
    render(
      <DetailKeluhan
        csrfToken="csrf"
        ticketId={ID}
        klien={klienUji({
          catatTanggapan,
          detail: () => ok(detail({ forwards: [{ partner_id: PARTNER, forwarded_at: "2027-03-01T02:00:00Z" }] })),
        })}
      />,
    );
    fireEvent.change(await screen.findByLabelText(/Tanggapan rekanan yang diterima/), { target: { value: "Sudah dikoreksi." } });
    fireEvent.click(screen.getByRole("button", { name: "Catat tanggapan" }));
    expect(await screen.findByText("Tanggapan rekanan dicatat.")).toBeTruthy();
    expect(catatTanggapan).toHaveBeenCalledWith(ID, "Sudah dikoreksi.");
  });

  test("403 dan 404 tidak menampilkan data; teks pasien tidak pernah ke console", async () => {
    const a = render(<DetailKeluhan csrfToken="csrf" ticketId={ID} klien={klienUji({ detail: () => gagal(403) })} />);
    expect(await screen.findByText("Tidak ada akses")).toBeTruthy();
    a.unmount();
    render(<DetailKeluhan csrfToken="csrf" ticketId={ID} klien={klienUji({ detail: () => gagal(404) })} />);
    const peringatan = await screen.findByRole("alert");
    expect(within(peringatan).getByText("Tiket tidak ditemukan.")).toBeTruthy();
    for (const s of Object.values(konsol)) expect(s).not.toHaveBeenCalled();
  });
});

describe("klien dan halaman", () => {
  test("galat dipetakan dari kode, bukan dari isi respons; galat 'belum diteruskan' punya pesan khusus", () => {
    expect(galat(409, amplopGalat(RC.konflikStatus, undefined, "x")).pesan).toMatch(/Tiket sudah Selesai/);
    expect(galat(500, null).pesan).toBe("Permintaan gagal. Coba lagi.");
    const g = galat(422, amplopGalat(RC.dataTidakValid, [{ field: "ticket", code: "not_forwarded", message: "x" }]));
    expect(g.pesan).toMatch(/belum diteruskan/);
  });

  test("klien mengirim token CSRF, memakai jalur BFF, dan mengubah kegagalan jaringan menjadi 503", async () => {
    const dipanggil: Request[] = [];
    const fetchUji = (r: Request) => {
      dipanggil.push(r);
      return Promise.resolve(
        new Response(JSON.stringify(amplopDaftar([], { has_more: false })), {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
      );
    };
    const k = buatKlienKeluhan("token-csrf", { basis: "http://bff.test/bff", fetch: fetchUji as unknown as typeof fetch });
    const h = await k.antrean("closed");
    expect(h.ok).toBe(true);
    expect(dipanggil[0]?.url).toBe("http://bff.test/bff/backoffice/v1/complaints?limit=20&status=closed");
    expect(dipanggil[0]?.headers.get("x-csrf-token")).toBe("token-csrf");
    const putus = buatKlienKeluhan("t", { basis: "http://bff.test/bff", fetch: (() => Promise.reject(new Error("putus"))) as unknown as typeof fetch });
    const g = await putus.detail(ID);
    expect(g.ok).toBe(false);
    if (!g.ok) expect(g.status).toBe(503);
  });

  test("format waktu WIB dan validasi UUID", () => {
    expect(formatWib("2027-03-01T01:01:00Z")).toBe("1 Mar 2027, 08.01 WIB");
    expect(formatWib(null)).toBe("-");
    expect(formatWib("bukan-waktu")).toBe("-");
    expect(uuidSah(PARTNER)).toBe(true);
    expect(uuidSah(` ${PARTNER} `)).toBe(true);
    expect(uuidSah("x")).toBe(false);
  });

  test("halaman mengekspor komponen bawaan", () => {
    expect(typeof halamanAntrean.default).toBe("function");
    expect(typeof halamanTiket.default).toBe("function");
  });
});
