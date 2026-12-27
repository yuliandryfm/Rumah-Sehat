import { describe, expect, test } from "vitest";
import { gabungHalaman } from "./halaman.ts";

interface Butir {
  readonly id: string;
  readonly nama: string | null;
  readonly bagian: "terdaftar" | "tidak_terdaftar";
}

const b = (id: string, nama: string | null, bagian: Butir["bagian"] = "terdaftar"): Butir => ({ id, nama, bagian });
const kunci = (x: Butir): string => x.id;

describe("gabungHalaman (TD-2321)", () => {
  test("tanpa kunci ganda: halaman baru disambung di belakang, urutan tetap", () => {
    const hasil = gabungHalaman([b("a", "Ani"), b("b", "Budi")], [b("c", "Citra"), b("d", "Dodi")], kunci);
    expect(hasil.map((x) => x.id)).toEqual(["a", "b", "c", "d"]);
  });

  test("peserta yang pindah ke bagian tidak lagi terdaftar hanya tampil sekali, dengan keadaan terbaru", () => {
    const lama = [b("a", "Ani"), b("b", "Budi"), b("c", "Citra")];
    const baru = [b("d", "Dodi"), b("b", null, "tidak_terdaftar")];
    const hasil = gabungHalaman(lama, baru, kunci);
    expect(hasil).toEqual([b("a", "Ani"), b("c", "Citra"), b("d", "Dodi"), b("b", null, "tidak_terdaftar")]);
    expect(hasil.filter((x) => x.id === "b")).toHaveLength(1);
    expect(hasil.some((x) => x.nama === "Budi")).toBe(false);
  });

  test("butir lain tidak ikut terbuang atau terduplikasi", () => {
    const lama = [b("a", "Ani"), b("b", "Budi"), b("c", "Citra"), b("e", "Eka")];
    const baru = [b("c", null, "tidak_terdaftar"), b("a", null, "tidak_terdaftar")];
    const hasil = gabungHalaman(lama, baru, kunci);
    expect(hasil.map((x) => x.id)).toEqual(["b", "e", "c", "a"]);
    expect(new Set(hasil.map((x) => x.id)).size).toBe(hasil.length);
  });

  test("kunci ganda di dalam halaman baru memakai yang terakhir", () => {
    const hasil = gabungHalaman([b("a", "Ani")], [b("b", "Budi"), b("b", null, "tidak_terdaftar")], kunci);
    expect(hasil).toEqual([b("a", "Ani"), b("b", null, "tidak_terdaftar")]);
  });

  test("daftar kosong dan halaman kosong", () => {
    expect(gabungHalaman([], [b("a", "Ani")], kunci)).toEqual([b("a", "Ani")]);
    expect(gabungHalaman([b("a", "Ani")], [], kunci)).toEqual([b("a", "Ani")]);
  });

  test("tidak mengubah larik masukan", () => {
    const lama = Object.freeze([b("a", "Ani"), b("b", "Budi")]);
    const baru = Object.freeze([b("b", null, "tidak_terdaftar")]);
    gabungHalaman(lama, baru, kunci);
    expect(lama.map((x) => x.id)).toEqual(["a", "b"]);
    expect(baru.map((x) => x.id)).toEqual(["b"]);
  });
});
