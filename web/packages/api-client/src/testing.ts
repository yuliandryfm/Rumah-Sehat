// Pembuat isi respons API untuk test web: bentuknya ditulis di satu tempat dan dikunci `amplop.test.ts`.
import { RC } from "./amplop.ts";

export function amplop(data: unknown): Record<string, unknown> {
  return { metadata: { rc: RC.sukses, message: "Berhasil" }, data };
}

export function amplopDaftar(items: readonly unknown[], halaman?: { has_more: boolean; next_cursor?: string | null }): Record<string, unknown> {
  return amplop({ items, ...halaman });
}

export function amplopGalat(kode: string, errors?: readonly unknown[], pesan = "Pesan uji"): Record<string, unknown> {
  return { metadata: { rc: kode, message: pesan, ...(errors === undefined ? {} : { errors }) }, data: {} };
}
