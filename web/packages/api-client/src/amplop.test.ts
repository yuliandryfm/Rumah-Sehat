// Bentuk isi respons API yang dibaca web, ditulis harfiah (bukan lewat pembuat test) supaya perubahan format terlihat.
import { readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";
import { RC, bacaDaftar, bacaData, bacaGalat, bacaHalaman, bacaItems, pesanPerIsian } from "./amplop.ts";
import { amplop, amplopDaftar, amplopGalat } from "./testing.ts";

describe("format respons API", () => {
  const galat = {
    response_code: "4220001",
    response_description: "Data tidak valid",
    errors: [
      { field: "nik", code: "invalid", message: "NIK salah" },
      { field: "nik", code: "x", message: "kedua" },
      null,
      { field: 1, message: "x" },
    ],
  };

  test("pembuat test menghasilkan bentuk yang sama dengan kontrak", () => {
    expect(amplop({ a: 1 })).toEqual({ response_code: "2000000", response_description: "Berhasil", data: { a: 1 } });
    expect(amplopDaftar([1], { has_more: false })).toEqual({
      response_code: "2000000",
      response_description: "Berhasil",
      data: [1],
      meta: { has_more: false },
    });
    expect(amplopGalat("4220001", galat.errors, "Data tidak valid")).toEqual(galat);
  });

  test("galat: kode, pesan, dan isian yang sah dibaca", () => {
    const g = bacaGalat(galat);
    expect(g.kode).toBe(RC.dataTidakValid);
    expect(g.pesan).toBe("Data tidak valid");
    expect(g.errors).toEqual([
      { field: "nik", message: "NIK salah", code: "invalid" },
      { field: "nik", message: "kedua", code: "x" },
    ]);
    expect(pesanPerIsian(g)).toEqual({ nik: "NIK salah" });
  });

  test.each([null, undefined, "teks", 1, [], {}, { errors: "x" }])("isi asing %j tidak melempar", (badan) => {
    expect(bacaGalat(badan)).toEqual({ kode: null, pesan: null, errors: [] });
    expect(bacaData(badan)).toBeUndefined();
    expect(bacaDaftar(badan)).toBeNull();
    expect(bacaHalaman(badan)).toEqual({ items: [], hasMore: false, nextCursor: null });
  });

  test("data, daftar, dan halaman", () => {
    expect(bacaData(amplop({ a: 1 }))).toEqual({ a: 1 });
    expect(bacaItems(amplopDaftar([1, 2]))).toEqual([1, 2]);
    expect(bacaHalaman(amplopDaftar([1], { has_more: true, next_cursor: "c" }))).toEqual({ items: [1], hasMore: true, nextCursor: "c" });
    expect(bacaHalaman(amplopDaftar([], { has_more: false, next_cursor: null }))).toEqual({ items: [], hasMore: false, nextCursor: null });
  });
});

describe("konstanta RC", () => {
  const registry = readFileSync(new URL("../../../../docs/05-response-codes.md", import.meta.url), "utf8");
  test.each(Object.entries(RC))("%s (%s) terdaftar di docs/05-response-codes.md", (_nama, kode) => {
    expect(registry).toMatch(new RegExp(`^\\|\\s*\`${kode}\`\\s*\\|\\s*\\d{3}\\s*\\|`, "m"));
  });
  test("nilai unik", () => {
    expect(new Set(Object.values(RC)).size).toBe(Object.keys(RC).length);
  });
});
