export type JenisPasangan = "teks" | "non-teks" | "larangan-teks";

export interface Pasangan {
  id: string;
  fg: string;
  bg: string[];
  jenis: JenisPasangan;
}

export interface BarisKontras {
  id: string;
  fg: string;
  bg: string;
  rasio: number;
  syarat: number;
  jenis: JenisPasangan;
  lulus: boolean;
  catatan: string;
}

export const PASANGAN: Pasangan[];
export function bacaWarna(css: string): Map<string, string>;
export function luminance(hex: string): number;
export function rasioKontras(hexA: string, hexB: string): number;
export function periksaKontras(css: string, pasangan?: Pasangan[]): BarisKontras[];

export interface PasanganWatermark {
  id: string;
  fg: string[];
  bg: string[];
  jenis: "teks" | "non-teks";
}

export const PASANGAN_WATERMARK: PasanganWatermark[];
export function bacaOpasitasWatermark(css: string): number;
export function campur(atas: string, bawah: string, alfa: number): string;
export function periksaWatermark(css: string, pasangan?: PasanganWatermark[]): BarisKontras[];

/** Komposit Back Office arah 4 hijau (CR-055): pendar pita dan watermark sebagai warna campuran. */
export const PASANGAN_KOMPOSIT: PasanganWatermark[];
export function bacaAlfa(css: string, nama: string): number;
export function turunanBackoffice(css: string): Map<string, string>;
export function periksaKomposit(css: string, pasangan?: PasanganWatermark[]): BarisKontras[];
