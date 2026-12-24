// TD-1700: riwayat status tiket di ponsel 390 px. Berkas terpisah dari keluhan.test.tsx supaya tidak bertabrakan dengan
// perubahan tabel antrean keluhan (TD-1540/TD-1542). Aturan CSS dibuktikan E2E.
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test } from "vitest";
import type { KlienKeluhan } from "../../lib/keluhan/klien.ts";
import type { DetailKeluhan as Detail } from "../../lib/keluhan/model.ts";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";
import { DetailKeluhan } from "./DetailKeluhan.tsx";

afterEach(cleanup);

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";

const detail: Detail = {
  ticket_id: ID,
  ticket_number: "TK-270301-2HQ8WN",
  category: "payment",
  status: "in_progress",
  created_at: "2027-03-01T01:01:00Z",
  status_changed_at: "2027-03-01T02:00:00Z",
  patient_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c",
  related_order: null,
  messages: [],
  forwards: [],
  status_history: [
    { version: 1, from_status: null, to_status: "new", actor_type: "patient", created_at: "2027-03-01T01:01:00Z" },
    { version: 2, from_status: "new", to_status: "in_progress", actor_type: "rs_admin", created_at: "2027-03-01T02:00:00Z" },
  ],
};

const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const klien: KlienKeluhan = {
  antrean: tidakDipakai,
  detail: () => Promise.resolve({ ok: true as const, data: detail }),
  ubahStatus: tidakDipakai,
  balas: tidakDipakai,
  teruskan: tidakDipakai,
  catatTanggapan: tidakDipakai,
};

// trace: TD-1700 (riwayat status tiket di ponsel 390 px)
describe("riwayat status tiket di ponsel", () => {
  test("Waktu dan status tujuan tetap; status asal dan pelaku berlabel di bawah status tujuan", async () => {
    render(<DetailKeluhan csrfToken="csrf" ticketId={ID} klien={klien} />);
    const tabel = await screen.findByRole("table", { name: "Riwayat status tiket" });
    periksaTabelRingkas(tabel, { tetap: ["Waktu (WIB)", "Ke"], sembunyi: ["Dari", "Oleh"], label: ["Dari", "Oleh"] });
    const [awal, proses] = [...tabel.querySelectorAll("tbody tr")];
    // Negatif: tiket baru tanpa status asal ditandai strip, bukan butir kosong.
    expect(awal?.querySelector(".rs-sel-utama")?.textContent).toBe("BaruDari-OlehPasien");
    expect(proses?.querySelector(".rs-sel-utama")?.textContent).toBe("DiprosesDariBaruOlehLayanan Pelanggan");
  });
});
