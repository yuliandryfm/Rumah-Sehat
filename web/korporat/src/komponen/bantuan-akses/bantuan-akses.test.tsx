import { RC } from "@rs/api-client";
import { amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { renderToString } from "react-dom/server";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import * as halaman from "../../app/(publik)/bantuan-akses/page.tsx";
import { PESAN_TERHUBUNG_BANTUAN, galatAjukan, type KlienBantuan } from "../../lib/bantuan-akses/klien.ts";
import { FormBantuanAkses } from "./FormBantuanAkses.tsx";

beforeAll(() => {
  document.documentElement.lang = "id";
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const PESAN_SERAGAM = "Permintaan diterima. Bila email terdaftar sebagai akun HR, pemberitahuan dikirim ke email tersebut.";
const EMAIL = "hr@perusahaan.example";

function klien(o: Partial<KlienBantuan> = {}): KlienBantuan {
  return {
    ajukan: () => Promise.resolve({ ok: true, data: { message: PESAN_SERAGAM } }),
    batalkan: vi.fn<KlienBantuan["batalkan"]>(),
    ...o,
  };
}

const isi = (label: string, nilai: string) => {
  fireEvent.change(screen.getByLabelText(label), { target: { value: nilai } });
};
function isiSemua() {
  isi("Email akun HR", EMAIL);
  isi("Nama lengkap", "Nama HR Sintetis");
  fireEvent.click(screen.getByLabelText("Nomor WhatsApp hilang"));
  isi("Keterangan (opsional)", "Ponsel hilang");
}
const kirim = () => {
  fireEvent.click(screen.getByRole("button", { name: /Kirim permintaan|Coba lagi/ }));
};

async function pelanggaranA11y(wadah: HTMLElement): Promise<string[]> {
  const hasil = await axe.run(wadah, {
    runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"] },
    rules: { "color-contrast": { enabled: false } },
  });
  return hasil.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

// trace: ADR-032 7.3 Pengajuan; US-1904 AC8
describe("FormBantuanAkses: isian dan teks (rancangan §3.1)", () => {
  test("halaman publik tanpa penjaga sesi; teks pengantar, larangan petugas, nomor baru tidak diminta, tautan kode pemulihan", () => {
    expect(halaman.metadata).toEqual({ title: "Bantuan akses" });
    expect(halaman.default.constructor.name).not.toBe("AsyncFunction");
    render(<halaman.default />);
    expect(screen.getByRole("heading", { level: 1, name: "Ajukan pemulihan akses akun HR" })).toBeDefined();
    expect(screen.getByText(/tidak dapat masuk karena nomor WhatsApp hilang atau berganti dan tidak memiliki kode pemulihan/)).toBeDefined();
    expect(screen.getByText("Petugas Ruang Sehat tidak akan pernah meminta kode masuk, password, atau kode pemulihan Anda.")).toBeDefined();
    expect(screen.getByText(/Nomor WhatsApp baru tidak diminta di sini/)).toBeDefined();
    expect(screen.getByRole("link", { name: "Masuk dengan kode pemulihan di halaman masuk." }).getAttribute("href")).toBe("/auth/login");
    // Kontak Layanan Pelanggan [TIDAK DIKETAHUI] (TD-179): tidak ada nomor, alamat email, atau placeholder.
    expect(document.body.textContent).not.toMatch(/\[|@|\+62|\b0\d{2,}/);
  });

  test("negatif: tanpa isian password, kode, OTP, atau nomor; hanya empat nama isian kontrak", () => {
    render(<FormBantuanAkses klien={klien()} />);
    expect(document.querySelector('input[type="password"]')).toBeNull();
    expect(document.querySelector('[autocomplete="one-time-code"], input[type="tel"]')).toBeNull();
    const nama = [...document.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("input, textarea, select")].map((e) => e.name);
    expect([...new Set(nama)].sort()).toEqual(["email", "note", "reason_code", "requester_name"]);
    for (const n of nama) expect(["code", "otp", "password", "phone", "recovery_code", "new_phone"]).not.toContain(n);
    for (const l of [...document.querySelectorAll("label, legend")].map((e) => e.textContent)) {
      expect(l).not.toMatch(/kode|password|sandi|OTP/i);
    }
  });
});

describe("FormBantuanAkses: kirim dan respons", () => {
  test("202 → judul Permintaan diterima, pesan server sebagai teks, formulir hilang, email tidak dipantulkan", async () => {
    const ajukan = vi.fn<KlienBantuan["ajukan"]>(() => Promise.resolve({ ok: true, data: { message: `${PESAN_SERAGAM} <img src=x onerror=alert(1)>` } }));
    render(<FormBantuanAkses klien={klien({ ajukan })} />);
    isiSemua();
    kirim();
    const judul = await screen.findByRole("heading", { level: 1, name: "Permintaan diterima" });
    await waitFor(() => {
      expect(document.activeElement).toBe(judul);
    });
    expect(screen.getByRole("status").textContent).toContain(PESAN_SERAGAM);
    expect(document.querySelector("img")).toBeNull();
    expect(document.querySelector("form")).toBeNull();
    expect(document.body.textContent).not.toContain(EMAIL);
    expect(screen.getByRole("link", { name: "Kembali ke halaman masuk" }).getAttribute("href")).toBe("/auth/login");
    expect(ajukan).toHaveBeenCalledWith({ email: EMAIL, requester_name: "Nama HR Sintetis", reason_code: "lost_number", note: "Ponsel hilang" });
  });

  test("negatif: kosong → ringkasan galat, galat per isian, fokus ke email; server tidak dipanggil", async () => {
    const ajukan = vi.fn<KlienBantuan["ajukan"]>();
    render(<FormBantuanAkses klien={klien({ ajukan })} />);
    kirim();
    expect(await screen.findByText("Ada 3 isian yang perlu diperbaiki.")).toBeDefined();
    expect(screen.getByText("Pilih alasan.")).toBeDefined();
    const email = screen.getByLabelText("Email akun HR");
    expect(email.getAttribute("aria-invalid")).toBe("true");
    await waitFor(() => {
      expect(document.activeElement).toBe(email);
    });
    expect(ajukan).not.toHaveBeenCalled();
  });

  test("negatif (flag mati): 404 → 'belum tersedia', isian tetap ada, tombol Coba lagi", async () => {
    render(<FormBantuanAkses klien={klien({ ajukan: () => Promise.resolve(galatAjukan(404, amplopGalat(RC.tidakDitemukan))) })} />);
    isiSemua();
    kirim();
    expect(await screen.findByText("Layanan pemulihan akses belum tersedia.")).toBeDefined();
    expect(screen.getByLabelText<HTMLInputElement>("Email akun HR").value).toBe(EMAIL);
    expect(screen.getByLabelText<HTMLInputElement>("Nama lengkap").value).toBe("Nama HR Sintetis");
    expect(screen.getByLabelText<HTMLInputElement>("Nomor WhatsApp hilang").checked).toBe(true);
    expect(screen.getByLabelText<HTMLTextAreaElement>("Keterangan (opsional)").value).toBe("Ponsel hilang");
    expect(screen.getByRole("button", { name: "Coba lagi" })).toBeDefined();
  });

  test("negatif: 422 dari server → pesan server di isian itu, fokus ke isian galat", async () => {
    const g = galatAjukan(422, amplopGalat(RC.dataTidakValid, [{ field: "requester_name", code: "invalid_characters", message: "Memuat karakter yang tidak diizinkan" }]));
    render(<FormBantuanAkses klien={klien({ ajukan: () => Promise.resolve(g) })} />);
    isiSemua();
    kirim();
    expect(await screen.findByText("Memuat karakter yang tidak diizinkan")).toBeDefined();
    const nama = screen.getByLabelText("Nama lengkap");
    expect(nama.getAttribute("aria-invalid")).toBe("true");
    await waitFor(() => {
      expect(document.activeElement).toBe(nama);
    });
  });

  test.each([
    [0, PESAN_TERHUBUNG_BANTUAN],
    [429, "Terlalu banyak permintaan. Coba lagi beberapa saat lagi."],
    [503, "Layanan sedang tidak dapat memproses permintaan. Coba lagi nanti."],
    [500, "Permintaan belum terkirim. Isian Anda masih ada; coba lagi."],
  ])("negatif: gagal %s → pesan tetap, isian tetap ada", async (status, pesan) => {
    const h = status === 0 ? { ok: false as const, status: 0, pesan: PESAN_TERHUBUNG_BANTUAN, isian: {} } : galatAjukan(status, {});
    render(<FormBantuanAkses klien={klien({ ajukan: () => Promise.resolve(h) })} />);
    isiSemua();
    kirim();
    expect(await screen.findByText(pesan)).toBeDefined();
    expect(screen.getByRole("alert").textContent).toContain("Permintaan belum terkirim");
    expect(screen.getByLabelText<HTMLInputElement>("Email akun HR").value).toBe(EMAIL);
  });

  test("negatif: tidak ada data yang ditulis ke localStorage atau sessionStorage", async () => {
    const tulis = vi.spyOn(Storage.prototype, "setItem");
    render(<FormBantuanAkses klien={klien()} />);
    isiSemua();
    kirim();
    await screen.findByRole("heading", { level: 1, name: "Permintaan diterima" });
    expect(tulis).not.toHaveBeenCalled();
    expect(localStorage.length).toBe(0);
    expect(sessionStorage.length).toBe(0);
  });

  test("tombol terkunci 'Mengirim...' selama pengiriman; klik ganda tidak mengirim dua kali (KU-05)", async () => {
    const ajukan = vi.fn<KlienBantuan["ajukan"]>(() => new Promise(() => undefined));
    render(<FormBantuanAkses klien={klien({ ajukan })} />);
    isiSemua();
    kirim();
    const b = await screen.findByRole("button", { name: "Mengirim..." });
    expect(b.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(b);
    expect(ajukan).toHaveBeenCalledTimes(1);
  });
});

describe("FormBantuanAkses: sebelum hidrasi", () => {
  test("HTML SSR: fieldset terkunci, form POST ke /bantuan-akses (bukan GET)", () => {
    const html = renderToString(<FormBantuanAkses klien={klien()} />);
    const tagForm = /<form[^>]*>/.exec(html)?.[0] ?? "";
    expect(tagForm).toContain('method="post"');
    expect(tagForm).toContain('action="/bantuan-akses"');
    expect(html).toMatch(/<fieldset disabled=""[^>]*class="kp-fieldset"/);
    expect(html).toContain("<noscript>");
  });
});

describe("FormBantuanAkses: aksesibilitas otomatis (axe-core)", () => {
  test("halaman, keadaan galat, dan layar diterima: tanpa pelanggaran", async () => {
    const { container } = render(<halaman.default />);
    expect(await pelanggaranA11y(container)).toEqual([]);
    cleanup();
    const r = render(
      <main>
        <FormBantuanAkses klien={klien()} />
      </main>,
    );
    kirim();
    await screen.findByText("Ada 3 isian yang perlu diperbaiki.");
    expect(await pelanggaranA11y(r.container)).toEqual([]);
    isiSemua();
    kirim();
    await screen.findByRole("heading", { level: 1, name: "Permintaan diterima" });
    expect(await pelanggaranA11y(r.container)).toEqual([]);
  });
});
