import { amplop } from "@rs/api-client/testing";
import type React from "react";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import { buatKlienTagihan, type KlienTagihan, type SimulasiBayar } from "../../lib/tagihan/klien.ts";
import {
  jenisMetode,
  kelompokDigit,
  luhnSah,
  nomorVaSimulasi,
  periksaKartu,
  rapikanMasaBerlaku,
  rapikanNomorKartu,
} from "../../lib/tagihan/simulasi.ts";
import { ISI_QR_SIMULASI, JALUR_QR_SIMULASI, MODUL_QR_SIMULASI } from "./qr-simulasi.ts";
import { MERCHANT_SIMULASI } from "./PanelMetodeSimulasi.tsx";
import { SimulasiPembayaran } from "./SimulasiPembayaran.tsx";

beforeAll(() => {
  document.documentElement.lang = "id";
});
const dipasang: string[] = [];
/** Memasang properti `navigator` yang tidak ada di jsdom (clipboard, sendBeacon); dilepas sesudah tiap test. */
function pasangNavigator(nama: string, nilai: unknown): void {
  Object.defineProperty(navigator, nama, { value: nilai, configurable: true });
  dipasang.push(nama);
}
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  for (const nama of dipasang.splice(0)) Reflect.deleteProperty(navigator, nama);
});

async function pelanggaranA11y(wadah: HTMLElement): Promise<string[]> {
  const hasil = await axe.run(wadah, {
    runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"] },
    rules: { "color-contrast": { enabled: false } },
  });
  return hasil.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

const dalamMain = { wrapper: ({ children }: { children: React.ReactNode }) => <main>{children}</main> };

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const REF = "KP-261210-7K3QXP";
const NOMOR = "IV-261206-7K3QXP";

/** Nama metode seperti di daftar metode HR (nama tampilan tarif), sengaja berbeda dari turunan kode metode. */
const NAMA_METODE: Readonly<Record<string, string>> = {
  QRIS: "QRIS Contoh",
  CREDIT_CARD: "Kartu Kredit",
  VIRTUAL_ACCOUNT_BCA: "Virtual Account Bank Contoh",
  VIRTUAL_ACCOUNT_BRI: "Virtual Account Bank Uji",
};

const simulasi = (method_code: string, status: SimulasiBayar["attempt"]["status"] = "instruction_issued"): SimulasiBayar => ({
  gateway_order_ref: REF,
  b2b_invoice_id: ID,
  invoice_number: NOMOR,
  method_display_name: NAMA_METODE[method_code] ?? method_code,
  attempt: {
    b2b_payment_attempt_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a20",
    method_code,
    method_display_name: NAMA_METODE[method_code] ?? method_code,
    invoice_amount_idr: 3_052_500,
    fee_idr: method_code === "QRIS" ? 0 : 4_000,
    amount_idr: method_code === "QRIS" ? 3_052_500 : 3_056_500,
    status,
    created_at: "2026-12-10T03:00:00Z",
    expires_at: "2026-12-10T04:00:00Z",
  },
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const klien = (o: Partial<KlienTagihan>): KlienTagihan => ({
  daftar: tidakDipakai,
  detail: tidakDipakai,
  unduh: tidakDipakai,
  pilihanBayar: tidakDipakai,
  bayar: tidakDipakai,
  lanjutkan: tidakDipakai,
  simulasi: tidakDipakai,
  hasilSimulasi: tidakDipakai,
  ...o,
});

/** Kartu sintetis berformat sah (Luhn) dan isian lain yang dipakai untuk mencari kebocoran. */
const KARTU = { nomor: "4111111111111111", nama: "Uji Simulasi Kartu", masa: "1239", cvv: "737" } as const;

const isi = (label: string, nilai: string): void => {
  fireEvent.change(screen.getByLabelText(label), { target: { value: nilai } });
};

describe("bantuan simulasi per metode", () => {
  test("jenis metode dari kode penyedia", () => {
    expect(jenisMetode("QRIS")).toBe("qris");
    expect(jenisMetode("CREDIT_CARD")).toBe("kartu");
    expect(jenisMetode("VIRTUAL_ACCOUNT_BCA")).toBe("va");
    expect(jenisMetode("VIRTUAL_ACCOUNT_")).toBe("lain");
    expect(jenisMetode("PAYLATER")).toBe("lain");
  });

  test("nomor VA simulasi 16 digit, tetap per referensi, berbeda antar-referensi; referensi tak sah = kosong", () => {
    const a = nomorVaSimulasi(REF);
    expect(a).toMatch(/^\d{16}$/);
    expect(nomorVaSimulasi(REF)).toBe(a);
    expect(nomorVaSimulasi("KP-261210-7K3QXQ")).not.toBe(a);
    expect(nomorVaSimulasi("KP-261210-7K3QXI")).toBe("");
    expect(kelompokDigit("1234567890123456")).toBe("1234 5678 9012 3456");
  });

  test("Luhn, perapian isian, dan validasi kartu (negatif: Luhn salah, kedaluwarsa, bulan 13, CVV pendek)", () => {
    expect(luhnSah("4111111111111111")).toBe(true);
    expect(luhnSah("4111111111111112")).toBe(false);
    expect(luhnSah("41a1")).toBe(false);
    expect(rapikanNomorKartu("4111-1111 1111x1111 999")).toBe("4111 1111 1111 1111 999");
    expect(rapikanMasaBerlaku("1239")).toBe("12/39");
    const kini = new Date("2026-12-18T03:00:00Z");
    const sah = { nomor: "4111 1111 1111 1111", nama: "Uji", masaBerlaku: "12/26", cvv: "123" };
    expect(periksaKartu(sah, kini)).toEqual({});
    expect(Object.keys(periksaKartu({ nomor: "4111 1111 1111 1112", nama: " ", masaBerlaku: "11/26", cvv: "12" }, kini)).sort()).toEqual([
      "cvv",
      "masaBerlaku",
      "nama",
      "nomor",
    ]);
    expect(periksaKartu({ ...sah, masaBerlaku: "13/30" }, kini).masaBerlaku).toMatch(/BB\/TT/);
    expect(periksaKartu({ ...sah, nomor: "" }, kini).nomor).toBe("Isi nomor kartu.");
    // American Express (awalan 37): CVV 4 digit.
    expect(periksaKartu({ ...sah, nomor: "378282246310005", cvv: "123" }, kini).cvv).toMatch(/4 digit/);
    expect(periksaKartu({ ...sah, nomor: "378282246310005", cvv: "1234" }, kini)).toEqual({});
  });

  test("QR statis hanya berisi teks demo, matriks persegi utuh", () => {
    expect(ISI_QR_SIMULASI).toMatch(/SIMULASI/);
    expect(ISI_QR_SIMULASI).not.toMatch(/\d{4,}/);
    expect(MODUL_QR_SIMULASI).toBe(33);
    // Tiga pola penanda posisi 7x7 di pojok: baris pertama dimulai dan diakhiri garis 7 modul.
    expect(JALUR_QR_SIMULASI.startsWith("M0 0h7v1h-7z")).toBe(true);
    expect(JALUR_QR_SIMULASI).toContain("M26 0h7v1h-7z");
    expect(JALUR_QR_SIMULASI).toContain("M0 32h7v1h-7z");
  });
});

describe("halaman bayar tiruan per metode (SIMULASI)", () => {
  test("QRIS: QR statis, merchant DEMO, nominal, batas waktu, catatan simulasi; pilihan hasil tetap ada", async () => {
    const { container } = render(<SimulasiPembayaran csrfToken="c" referensi={REF} klien={klien({ simulasi: () => ok(simulasi("QRIS")) })} />, dalamMain);
    expect(await screen.findByRole("heading", { name: "Bayar dengan QRIS Contoh" })).toBeTruthy();
    expect(screen.getByRole("img", { name: /Kode QR simulasi/ })).toBeTruthy();
    expect(screen.getByText(MERCHANT_SIMULASI)).toBeTruthy();
    expect(screen.getByText(/tidak dapat dibayar dengan aplikasi sungguhan/)).toBeTruthy();
    expect(screen.getAllByText("Rp3.052.500").length).toBeGreaterThan(0);
    expect(screen.getAllByText(/WIB$/).length).toBeGreaterThan(0);
    expect(screen.getAllByRole("button").map((b) => b.textContent)).toEqual([
      "Simulasikan pembayaran berhasil",
      "Simulasikan pembayaran gagal",
      "Simulasikan batas waktu habis",
    ]);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("VA: judul dan rincian memakai nama metode pilihan HR (TD-1741), nomor VA, tombol salin, langkah umum", async () => {
    const tulis = vi.fn<(t: string) => Promise<void>>(() => Promise.resolve());
    pasangNavigator("clipboard", { writeText: tulis });
    const { container } = render(
      <SimulasiPembayaran csrfToken="c" referensi={REF} klien={klien({ simulasi: () => ok(simulasi("VIRTUAL_ACCOUNT_BCA")) })} />,
      dalamMain,
    );
    expect(await screen.findByRole("heading", { name: "Bayar dengan Virtual Account Bank Contoh" })).toBeTruthy();
    // Negatif: nama turunan kode metode (huruf besar dari kode DOKU) tidak pernah tampil.
    expect(container.textContent).not.toContain("BCA");
    const rincian = screen.getByRole("region", { name: "Rincian pembayaran" });
    expect(within(rincian).getByText("Virtual Account Bank Contoh")).toBeTruthy();
    const nomor = nomorVaSimulasi(REF);
    expect(screen.getByText(kelompokDigit(nomor))).toBeTruthy();
    expect(screen.getByRole("heading", { name: "Cara bayar" })).toBeTruthy();
    expect(screen.getAllByText("Rp3.056.500", { exact: false }).length).toBeGreaterThan(0);
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Salin nomor VA" }));
    expect(await screen.findByText("Nomor VA disalin.")).toBeTruthy();
    expect(tulis).toHaveBeenCalledWith(nomor);
  });

  test("VA: salin gagal = arahan salin manual", async () => {
    pasangNavigator("clipboard", { writeText: () => Promise.reject(new Error("ditolak")) });
    render(<SimulasiPembayaran csrfToken="c" referensi={REF} klien={klien({ simulasi: () => ok(simulasi("VIRTUAL_ACCOUNT_BRI")) })} />, dalamMain);
    fireEvent.click(await screen.findByRole("button", { name: "Salin nomor VA" }));
    expect(await screen.findByText(/Salin nomor secara manual/)).toBeTruthy();
  });

  test("kartu: banner, isian tanpa name dan autocomplete off; format salah ditolak tanpa lanjut ke hasil", async () => {
    const { container } = render(
      <SimulasiPembayaran csrfToken="c" referensi={REF} klien={klien({ simulasi: () => ok(simulasi("CREDIT_CARD")) })} />,
      dalamMain,
    );
    expect(await screen.findByText("Simulasi: jangan masukkan kartu asli")).toBeTruthy();
    const isian = [...container.querySelectorAll("form input")];
    expect(isian).toHaveLength(4);
    for (const el of isian) {
      expect(el.getAttribute("name")).toBeNull();
      expect(el.getAttribute("autocomplete")).toBe("off");
    }
    expect(container.querySelector("form")?.getAttribute("action")).toBeNull();
    expect(screen.queryByRole("button", { name: /Simulasikan/ })).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
    isi("Nomor kartu", "4111111111111112");
    isi("Nama pada kartu", "Uji");
    isi("Masa berlaku (BB/TT)", "0120");
    isi("CVV", "12");
    fireEvent.click(screen.getByRole("button", { name: "Lanjutkan (SIMULASI)" }));
    expect(await screen.findByText(/Nomor kartu tidak valid/)).toBeTruthy();
    expect(screen.getByText(/Kartu sudah kedaluwarsa/)).toBeTruthy();
    expect(screen.getByText("Isi CVV 3 digit di kartu.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Simulasikan/ })).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("kartu: tidak ada permintaan jaringan, penyimpanan, atau log yang membawa data kartu", async () => {
    const permintaan: string[] = [];
    const fetchBff = vi.fn(async (r: Request) => {
      permintaan.push(`${r.method} ${r.url} ${[...r.headers.entries()].join(";")} ${await r.clone().text()}`);
      const url = new URL(r.url);
      const data = url.pathname.endsWith("/outcomes") ? simulasi("CREDIT_CARD", "captured") : simulasi("CREDIT_CARD");
      return new Response(JSON.stringify(amplop(data)), { status: 200, headers: { "content-type": "application/json" } });
    });
    const fetchGlobal = vi.fn(() => Promise.reject(new Error("fetch global tidak boleh dipakai")));
    vi.stubGlobal("fetch", fetchGlobal);
    const kirimXhr = vi.spyOn(XMLHttpRequest.prototype, "send");
    const beacon = vi.fn(() => true);
    pasangNavigator("sendBeacon", beacon);
    const log = (["log", "info", "warn", "error", "debug"] as const).map((m) => vi.spyOn(console, m));
    localStorage.clear();
    sessionStorage.clear();

    const k = buatKlienTagihan("c", { fetch: fetchBff as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const { container } = render(<SimulasiPembayaran csrfToken="c" referensi={REF} klien={k} />, dalamMain);
    await screen.findByRole("heading", { name: "Bayar dengan Kartu Kredit" });
    isi("Nomor kartu", KARTU.nomor);
    isi("Nama pada kartu", KARTU.nama);
    isi("Masa berlaku (BB/TT)", KARTU.masa);
    isi("CVV", KARTU.cvv);
    fireEvent.click(screen.getByRole("button", { name: "Lanjutkan (SIMULASI)" }));
    expect(await screen.findByText("Format kartu simulasi valid")).toBeTruthy();
    // Data kartu sudah hilang dari halaman (formulir dilepas), dan pilihan hasil yang sudah ada muncul.
    expect(container.querySelector("form")).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole("heading", { name: "Pilih hasil pembayaran (SIMULASI)" }));
    expect(container.innerHTML).not.toContain("4111");
    fireEvent.click(screen.getByRole("button", { name: "Simulasikan pembayaran berhasil" }));
    expect(await screen.findByText("Pembayaran simulasi diterima dan invoice berstatus Lunas.")).toBeTruthy();

    await waitFor(() => {
      expect(permintaan).toHaveLength(2);
    });
    expect(permintaan[0]).toMatch(/^GET http:\/\/bff\.invalid\/bff\/v1\/corporate\/payment-simulations\/KP-261210-7K3QXP /);
    expect(permintaan[1]).toMatch(/^POST .*\/outcomes .*\{"outcome":"paid"\}$/);
    const rahasia = [KARTU.nomor, "4111 1111", KARTU.nama, "12/39", KARTU.masa, KARTU.cvv];
    for (const p of permintaan) for (const r of rahasia) expect(p).not.toContain(r);
    expect(fetchGlobal).not.toHaveBeenCalled();
    expect(kirimXhr).not.toHaveBeenCalled();
    expect(beacon).not.toHaveBeenCalled();
    expect(localStorage.length).toBe(0);
    expect(sessionStorage.length).toBe(0);
    for (const spy of log) {
      const isiLog = JSON.stringify(spy.mock.calls);
      for (const r of rahasia) expect(isiLog).not.toContain(r);
    }
  });

  test("setelah pembayaran diterima, Kembali ke invoice menjadi tombol utama satu-satunya (TD-1742)", async () => {
    const { container } = render(
      <SimulasiPembayaran
        csrfToken="c"
        referensi={REF}
        klien={klien({ simulasi: () => ok(simulasi("VIRTUAL_ACCOUNT_BCA")), hasilSimulasi: () => ok(simulasi("VIRTUAL_ACCOUNT_BCA", "captured")) })}
      />,
      dalamMain,
    );
    // Selama menunggu: tombol utama adalah hasil simulasi; kembali ke invoice hanya tautan teks.
    const tautanAwal = await screen.findByRole("link", { name: `Kembali ke invoice ${NOMOR}` });
    expect(tautanAwal.className).not.toContain("rs-btn");
    fireEvent.click(screen.getByRole("button", { name: "Simulasikan pembayaran berhasil" }));
    expect(await screen.findByText("Pembayaran simulasi diterima dan invoice berstatus Lunas.")).toBeTruthy();
    const kembali = screen.getAllByRole("link", { name: `Kembali ke invoice ${NOMOR}` });
    expect(kembali).toHaveLength(1);
    expect(kembali[0]?.className).toContain("rs-btn--primary");
    expect(kembali[0]?.getAttribute("href")).toBe(`/tagihan/${ID}`);
    expect(container.querySelectorAll(".rs-btn--primary")).toHaveLength(1);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("di luar status menunggu panel metode tidak tampil (QR/VA/kartu tidak dapat dipakai lagi)", async () => {
    for (const kode of ["QRIS", "VIRTUAL_ACCOUNT_BCA", "CREDIT_CARD"]) {
      render(<SimulasiPembayaran csrfToken="c" referensi={REF} klien={klien({ simulasi: () => ok(simulasi(kode, "expired")) })} />, dalamMain);
      expect(await screen.findAllByText("Batas waktu pembayaran habis")).toBeTruthy();
      expect(screen.queryByRole("heading", { name: /^Bayar dengan/ })).toBeNull();
      expect(screen.queryByRole("img", { name: /Kode QR/ })).toBeNull();
      expect(screen.queryByLabelText("Nomor kartu")).toBeNull();
      expect(screen.queryByRole("button", { name: /Simulasikan/ })).toBeNull();
      expect(screen.getByRole("link", { name: `Kembali ke invoice ${NOMOR}` }).className).toContain("rs-btn--primary");
      cleanup();
    }
  });
});
