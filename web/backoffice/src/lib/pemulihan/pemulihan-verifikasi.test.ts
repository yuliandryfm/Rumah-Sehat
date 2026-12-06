// trace: ADR-032 7.3 (J1, J2, J3, pemisahan tugas); rancangan A32-T15 §3.4, K-14; CHECK verifikasi backend (`validate_verification`)
import { describe, expect, test } from "vitest";
import { detail } from "../../komponen/pemulihan/testing/data.ts";
import {
  ISIAN_VERIFIKASI_KOSONG,
  TEKS,
  alasanNonaktifCatatVerifikasi,
  alasanNonaktifJ1,
  alasanNonaktifJ3,
  badanVerifikasi,
  periksaVerifikasi,
} from "./model.ts";

const PEER = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f0101";
const SEBELUM = Date.parse("2027-03-02T03:00:00Z");
const SESUDAH = Date.parse("2027-03-03T03:00:00Z");

describe("prasyarat verifikasi (P8b, K-14)", () => {
  test("Catat verifikasi nonaktif bila permintaan dicatat pemanggil", () => {
    expect(alasanNonaktifCatatVerifikasi(detail({ recorded_by_me: true }))).toBe(TEKS.pemisahanTugas);
    expect(alasanNonaktifCatatVerifikasi(detail())).toBeNull();
  });

  test("J1 butuh jawaban Konfirmasi rekan", () => {
    expect(alasanNonaktifJ1(detail())).toBe(TEKS.konfirmasiRekanDitunggu);
    expect(alasanNonaktifJ1(detail({ peer_responses: [{ peer_response_id: PEER, response: "reject", created_at: "2027-03-01T03:00:00Z" }] }))).toBe(
      TEKS.konfirmasiRekanDitunggu,
    );
    expect(alasanNonaktifJ1(detail({ peer_responses: [{ peer_response_id: PEER, response: "confirm", created_at: "2027-03-01T03:00:00Z" }] }))).toBeNull();
  });

  test("J3: nomor kantor baru diubah, bukan pendaftar, dan sebelum j3_available_at → nonaktif; tepat pada waktunya aktif", () => {
    expect(alasanNonaktifJ3(detail(), SEBELUM)).toBe("J3 dapat dicatat mulai 3 Mar 2027, 10.00 WIB");
    expect(alasanNonaktifJ3(detail(), SESUDAH)).toBeNull();
    expect(alasanNonaktifJ3(detail({ office_phone_recently_changed: true }), SESUDAH)).toBe(TEKS.nomorKantorBaruDiubah);
    expect(alasanNonaktifJ3(detail({ requester_is_registrant: false }), SESUDAH)).toBe(TEKS.hanyaPendaftar);
    expect(alasanNonaktifJ3(detail({ other_active_hr: 0, j3_available_at: "2027-03-01T03:00:00Z" }), SEBELUM)).toBeNull();
  });
});

describe("isian dan badan verifikasi (P8b)", () => {
  const d = detail({ peer_responses: [{ peer_response_id: PEER, response: "confirm", created_at: "2027-03-01T03:00:00Z" }] });

  test("isian wajib: jalur, hasil, jawaban rekan (J1); J3 Berhasil wajib dua kotak dan nama", () => {
    expect(Object.keys(periksaVerifikasi(ISIAN_VERIFIKASI_KOSONG, d, SESUDAH)).sort()).toEqual(["hasil", "jalur"]);
    expect(Object.keys(periksaVerifikasi({ ...ISIAN_VERIFIKASI_KOSONG, jalur: "j1", hasil: "confirmed" }, d, SESUDAH))).toEqual(["peerResponseId"]);
    expect(Object.keys(periksaVerifikasi({ ...ISIAN_VERIFIKASI_KOSONG, jalur: "j3", hasil: "confirmed" }, d, SESUDAH)).sort()).toEqual([
      "namaPenerima",
      "nomorDitelepon",
      "penerimaMembenarkan",
    ]);
    expect(periksaVerifikasi({ ...ISIAN_VERIFIKASI_KOSONG, jalur: "j3", hasil: "failed" }, d, SESUDAH)).toEqual({});
    expect(periksaVerifikasi({ ...ISIAN_VERIFIKASI_KOSONG, jalur: "j3", hasil: "failed" }, d, SEBELUM).jalur).toBe("J3 dapat dicatat mulai 3 Mar 2027, 10.00 WIB");
    expect(periksaVerifikasi({ ...ISIAN_VERIFIKASI_KOSONG, jalur: "j3", hasil: "failed", namaPenerima: "a".repeat(121) }, d, SESUDAH).namaPenerima).toBeDefined();
    expect(periksaVerifikasi({ ...ISIAN_VERIFIKASI_KOSONG, jalur: "j3", hasil: "failed", catatan: "a".repeat(501) }, d, SESUDAH).catatan).toBe("Catatan paling banyak 500 karakter.");
  });

  test("negatif: jawaban rekan yang bukan Konfirmasi atau bukan milik permintaan ditolak di klien", () => {
    expect(
      periksaVerifikasi({ ...ISIAN_VERIFIKASI_KOSONG, jalur: "j1", hasil: "confirmed", peerResponseId: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f9999" }, d, SESUDAH).peerResponseId,
    ).toBeDefined();
  });

  test("badan J1 hanya kunci J1; badan J3 hanya kunci J3 (cocok dengan CHECK backend)", () => {
    const umum = { ...ISIAN_VERIFIKASI_KOSONG, nomorDitelepon: true, penerimaMembenarkan: true, namaPenerima: "Sari", catatan: " " };
    expect(badanVerifikasi({ ...umum, jalur: "j1", hasil: "confirmed", peerResponseId: PEER })).toEqual({
      route: "j1",
      outcome: "confirmed",
      peer_response_id: PEER,
      note: null,
    });
    expect(badanVerifikasi({ ...umum, jalur: "j3", hasil: "failed", peerResponseId: PEER, catatan: " tidak diangkat " })).toEqual({
      route: "j3",
      outcome: "failed",
      office_phone_called: true,
      requester_confirmed_in_person: true,
      contact_name: "Sari",
      note: "tidak diangkat",
    });
    expect(badanVerifikasi({ ...ISIAN_VERIFIKASI_KOSONG, jalur: "j3", hasil: "failed" })).toEqual({
      route: "j3",
      outcome: "failed",
      office_phone_called: false,
      requester_confirmed_in_person: false,
      contact_name: null,
      note: null,
    });
  });
});
