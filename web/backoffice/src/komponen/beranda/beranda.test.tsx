import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";
import { formatLama, inisialEmail, labelJumlah, menitSejak, nilaiJumlah, persenUmur, salam } from "../../lib/beranda/ringkas.ts";
import { jumlahTab } from "../NavTab.tsx";
import { muatData, PenyediaAntrean, type DataAntrean, type KlienBeranda } from "../PenyediaAntrean.tsx";
import { Beranda, KartuKeputusan, KartuKeuangan } from "./Beranda.tsx";

// trace: CR-055 paket 1 (Beranda staf dari endpoint yang sudah ada; opsi B owner 2026-12-08 07:53 UTC menyusul)

vi.mock("next/navigation", () => ({ usePathname: () => "/" }));

afterEach(() => {
  cleanup();
});

const SEKARANG = Date.parse("2027-03-01T07:20:00Z"); // 14.20 WIB
const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = () => Promise.resolve({ ok: false as const });

const identitas = (n: number) =>
  Array.from({ length: n }, (_, i) => ({
    identity_verification_request_id: `iv-${String(i)}`,
    full_name: `Pasien Sintetis ${String(i)}`,
    document_type: i % 2 === 0 ? "ktp" : "kk",
    submitted_at: new Date(SEKARANG - (i + 1) * 60 * 60_000).toISOString(),
  })) as never[];

const persetujuan = [
  { id: "fa-1", bank_reference: "MLN-UJI-001", amount_idr: 2_590_000, status: "pending_approval", requested_by_me: true },
  { id: "fa-2", bank_reference: "MLN-UJI-002", amount_idr: 1_000_000, status: "reversal_pending", requested_by_me: false },
] as never[];

function klien(o: Partial<KlienBeranda> = {}): KlienBeranda & { panggil: string[] } {
  const panggil: string[] = [];
  const catat =
    <A extends unknown[], R>(nama: string, f: (...a: A) => R) =>
    (...a: A): R => {
      panggil.push(nama);
      return f(...a);
    };
  return {
    panggil,
    identitas: catat("identitas", o.identitas ?? (() => ok({ items: identitas(3), hasMore: false }))),
    perusahaan: catat("perusahaan", o.perusahaan ?? (() => ok({ items: [], hasMore: false }))),
    pemulihan: catat("pemulihan", o.pemulihan ?? (() => ok({ items: [], hasMore: false }))),
    persetujuan: catat("persetujuan", o.persetujuan ?? (() => ok(persetujuan))),
    ringkasanMutasi: catat("ringkasanMutasi", o.ringkasanMutasi ?? (() => ok({ pending_count: 3, follow_up_count: 1, unallocated_idr: 500_000 }))),
  };
}

describe("ringkas: angka dan waktu Beranda", () => {
  test("labelJumlah: total pasti bila ada; tanpa total, has_more memberi batas bawah '20+'", () => {
    expect(labelJumlah({ items: identitas(3), hasMore: false })).toBe("3");
    expect(labelJumlah({ items: identitas(20), hasMore: true })).toBe("20+");
    expect(labelJumlah({ items: identitas(20), hasMore: true, total: 47 })).toBe("47");
    expect(labelJumlah({ items: [], hasMore: false, total: 0 })).toBe("0");
    expect(nilaiJumlah({ items: identitas(20), total: 47 })).toBe(47);
    expect(nilaiJumlah({ items: identitas(20) })).toBe(20);
  });

  test("menitSejak, formatLama, persenUmur (negatif dan tidak sah = 0)", () => {
    expect(menitSejak(new Date(SEKARANG - 379 * 60_000).toISOString(), SEKARANG)).toBe(379);
    expect(menitSejak("bukan-tanggal", SEKARANG)).toBe(0);
    expect(menitSejak(new Date(SEKARANG + 60_000).toISOString(), SEKARANG)).toBe(0);
    expect(formatLama(379)).toBe("6 j 19 m");
    expect(formatLama(5)).toBe("0 j 05 m");
    expect(formatLama(1440 + 180)).toBe("1 hari 3 j");
    expect(persenUmur(50, 100)).toBe(50);
    expect(persenUmur(0, 100)).toBe(4);
    expect(persenUmur(10, 0)).toBe(100);
  });

  test("salam menurut jam WIB; inisial dari email", () => {
    expect(salam(new Date("2027-03-01T01:00:00Z"))).toBe("Selamat pagi"); // 08.00 WIB
    expect(salam(new Date("2027-03-01T05:00:00Z"))).toBe("Selamat siang"); // 12.00 WIB
    expect(salam(new Date("2027-03-01T09:00:00Z"))).toBe("Selamat sore"); // 16.00 WIB
    expect(salam(new Date("2027-03-01T14:00:00Z"))).toBe("Selamat malam"); // 21.00 WIB
    expect(inisialEmail("rina.verifikator@contoh.id")).toBe("RV");
    expect(inisialEmail("ab@contoh.id")).toBe("AB");
    expect(inisialEmail("@contoh.id")).toBe("?");
  });
});

describe("jumlahTab", () => {
  test("hanya antrean yang angkanya tersedia; kosong, gagal, atau menu lain tanpa angka", () => {
    const d: DataAntrean = {
      identitas: { items: identitas(20), hasMore: true },
      perusahaan: { items: [], hasMore: false },
      pemulihan: null,
      persetujuan,
      dimuatPada: SEKARANG,
    };
    expect(jumlahTab("/verifikasi", d)).toBe("20+");
    expect(jumlahTab("/verifikasi-perusahaan", d)).toBeNull();
    expect(jumlahTab("/pemulihan-akses", d)).toBeNull();
    expect(jumlahTab("/persetujuan-keuangan", d)).toBe("2");
    expect(jumlahTab("/mutasi-bank", d)).toBeNull();
    expect(jumlahTab("/verifikasi", { dimuatPada: null })).toBeNull();
    expect(jumlahTab("/verifikasi", { identitas: { items: identitas(20), hasMore: true, total: 31 }, dimuatPada: 1 })).toBe("31");
  });
});

describe("muatData: hanya endpoint yang sudah ada, sesuai sub-peran", () => {
  test("Verifikator: identitas, perusahaan, pemulihan tab Terverifikasi; tanpa keuangan", async () => {
    const k = klien();
    const d = await muatData(k, ["Verifikator"], () => SEKARANG);
    expect([...k.panggil].sort()).toEqual(["identitas", "pemulihan", "perusahaan"]);
    expect(d.pemulihanTab).toBe("Terverifikasi");
    expect(d.mutasi).toBeUndefined();
    expect(d.persetujuan).toBeUndefined();
    expect(d.dimuatPada).toBe(SEKARANG);
  });

  test("Keuangan: persetujuan dan ringkasan mutasi; Super Admin hanya persetujuan; Layanan Pelanggan tab Baru", async () => {
    const k = klien();
    await muatData(k, ["Keuangan"]);
    expect([...k.panggil].sort()).toEqual(["persetujuan", "ringkasanMutasi"]);
    const k2 = klien();
    await muatData(k2, ["Super Admin"]);
    expect(k2.panggil).toEqual(["persetujuan"]);
    const k3 = klien();
    expect((await muatData(k3, ["Layanan Pelanggan"])).pemulihanTab).toBe("Baru");
    expect(k3.panggil).toEqual(["pemulihan"]);
  });

  test("negatif: galat per antrean menjadi null (bukan angka karangan); data opsi B tidak pernah diisi", async () => {
    const d = await muatData(klien({ identitas: gagal, ringkasanMutasi: gagal }), ["Verifikator", "Keuangan"]);
    expect(d.identitas).toBeNull();
    expect(d.mutasi).toBeNull();
    expect(d.perusahaan).toEqual({ items: [], hasMore: false });
    expect(d.invoiceLewat).toBeUndefined();
    expect(d.keputusan).toBeUndefined();
  });

  test("negatif: sub-peran tanpa antrean (Admin Konten) tidak memanggil apa pun", async () => {
    const k = klien();
    await muatData(k, ["Admin Konten"]);
    expect(k.panggil).toEqual([]);
  });
});

function pasang(sub: readonly string[], k: KlienBeranda) {
  return render(
    <PenyediaAntrean csrfToken="t" subPeran={sub} email="rina.verifikator@contoh.id" klien={k}>
      <Beranda sekarang={() => SEKARANG} />
    </PenyediaAntrean>,
  );
}

describe("Beranda staf", () => {
  test("Verifikator: salam, kartu antrean dengan angka, terlama, KTP/KK, tiga butir terlama, tautan antrean", async () => {
    pasang(["Verifikator"], klien());
    const kartu = await screen.findByRole("region", { name: "Verifikasi identitas" });
    await waitFor(() => {
      expect(within(kartu).getByText("3")).toBeDefined();
    });
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Selamat siang");
    expect(kartu.textContent).toContain("Terlama 3 j 00 m");
    expect(kartu.textContent).toContain("KTP 2 · KK 1");
    expect(within(kartu).getAllByRole("listitem")).toHaveLength(3);
    expect(within(kartu).getByRole("link", { name: "Buka antrean Verifikasi identitas" }).getAttribute("href")).toBe("/verifikasi");
    expect(screen.getByRole("region", { name: "Pemulihan akses HR" }).textContent).toContain("tab Terverifikasi");
    expect(screen.getByRole("list", { name: "Sub-peran Anda" }).textContent).toBe("Verifikator");
    expect(screen.getByText("rina.verifikator@contoh.id")).toBeDefined();
    expect(screen.queryByRole("region", { name: "Keuangan" })).toBeNull();
  });

  test("halaman penuh dengan has_more: '20+' dan rincian KTP/KK disembunyikan (tidak menghitung dari sebagian data)", async () => {
    pasang(["Verifikator"], klien({ identitas: () => ok({ items: identitas(20), hasMore: true }) }));
    const kartu = await screen.findByRole("region", { name: "Verifikasi identitas" });
    await waitFor(() => {
      expect(kartu.querySelector(".bo-q__besar")?.textContent).toBe("20+menunggu");
    });
    expect(kartu.textContent).not.toMatch(/KTP \d/);
    expect(document.querySelector(".bo-sebaran__atas")?.textContent).toBe("20+pekerjaan menunggu Anda");
  });

  test("Keuangan: kartu Persetujuan (diajukan oleh Anda, pembalik) dan Keuangan dari ringkasan mutasi", async () => {
    pasang(["Keuangan"], klien());
    const p = await screen.findByRole("region", { name: "Persetujuan Keuangan" });
    await waitFor(() => {
      expect(p.textContent).toContain("1 diajukan oleh Anda");
    });
    expect(p.textContent).toContain("MLN-UJI-002Pembalik");
    const f = screen.getByRole("region", { name: "Keuangan" });
    expect(f.textContent).toContain("Mutasi menunggu keputusan3");
    expect(f.textContent).toContain("Perlu tindak lanjut1");
  });

  test("negatif: kartu 'Invoice lewat jatuh tempo' dan 'Keputusan Anda 7 hari' tidak tampil tanpa data (endpoint belum ada)", async () => {
    pasang(["Keuangan", "Verifikator"], klien());
    await screen.findByRole("region", { name: "Keuangan" });
    expect(screen.queryByText("Invoice lewat jatuh tempo")).toBeNull();
    expect(screen.queryByRole("region", { name: "Keputusan Anda, 7 hari" })).toBeNull();
  });

  test("negatif: antrean gagal dimuat tampil pesan, bukan angka", async () => {
    pasang(["Verifikator"], klien({ identitas: gagal }));
    const kartu = await screen.findByRole("region", { name: "Verifikasi identitas" });
    await waitFor(() => {
      expect(kartu.textContent).toContain("Angka belum dapat dimuat");
    });
    expect(kartu.querySelector(".bo-q__besar")).toBeNull();
  });

  test("sub-peran tanpa antrean: ajakan memilih menu, tanpa permintaan API", () => {
    const k = klien();
    pasang(["Admin Konten"], k);
    expect(screen.getByText("Pilih menu di atas untuk memulai.")).toBeDefined();
    expect(k.panggil).toEqual([]);
  });

  test("kartu opsi B siap dipakai saat datanya ada", () => {
    render(<KartuKeuangan mutasi={{ pending_count: 0, follow_up_count: 0, unallocated_idr: 0 }} invoiceLewat={{ jumlah: 4 }} />);
    expect(screen.getByRole("region", { name: "Keuangan" }).textContent).toContain("Invoice lewat jatuh tempo4");
    cleanup();
    const perHari = ["Kam", "Jum", "Sab", "Min", "Sen", "Sel", "Rab"].map((label, i) => ({ label, jumlah: i }));
    render(<KartuKeputusan data={{ total: 21, perHari }} />);
    const k = screen.getByRole("region", { name: "Keputusan Anda, 7 hari" });
    expect(k.textContent).toContain("21");
    expect(k.textContent).toContain("Rab: 6 keputusan");
    expect(k.querySelector("svg")?.getAttribute("aria-hidden")).toBe("true");
  });
});
