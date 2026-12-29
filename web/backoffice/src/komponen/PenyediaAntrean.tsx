"use client";

import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { buatKlienRingkasanBeranda, type AntreanApi, type KeputusanApi, type InvoiceTerlambatApi, type KodeAntrean, type RingkasanAntreanApi } from "../lib/beranda/klien.ts";
import { invoiceDariApi, keputusanDariApi, type InvoiceLewatJatuhTempo, type KeputusanTujuhHari, type RingkasAntrean } from "../lib/beranda/ringkas.ts";
import { buatKlienMutasi, type ItemPersetujuan, type Ringkasan } from "../lib/mutasi/klien.ts";
import { buatKlienPemulihan } from "../lib/pemulihan/klien.ts";
import { TAB_ANTREAN, tabBawaan, type ItemPemulihan, type Saringan } from "../lib/pemulihan/model.ts";
import { buatKlienPerusahaan } from "../lib/perusahaan/klien.ts";
import type { ItemAntreanPerusahaan } from "../lib/perusahaan/model.ts";
import { KODE_APLIKASI } from "../lib/navigasi.ts";
import { buatKlienVerifikasi } from "../lib/verifikasi/klien.ts";
import type { ItemAntrean } from "../lib/verifikasi/model.ts";

type HasilSingkat<T> = { readonly ok: true; readonly data: T } | { readonly ok: false };

/**
 * Sumber angka Beranda dan tab (CR-055, opsi B KEPUTUSAN-1577/1584). Daftar antrean (halaman pertama `limit` 20) tetap
 * dipakai untuk tiga butir terlama; jumlah persis dan tertua menunggu dari `work-queue-summary`. Kartu "Keputusan
 * Anda" dan "Invoice lewat jatuh tempo" dari endpoint ringkasan masing-masing. Setiap pemanggilan gagal sendiri-sendiri.
 */
export interface KlienBeranda {
  identitas(): Promise<HasilSingkat<RingkasAntrean<ItemAntrean>>>;
  perusahaan(): Promise<HasilSingkat<RingkasAntrean<ItemAntreanPerusahaan>>>;
  pemulihan(saringan: Saringan): Promise<HasilSingkat<RingkasAntrean<ItemPemulihan>>>;
  persetujuan(): Promise<HasilSingkat<readonly ItemPersetujuan[]>>;
  ringkasanMutasi(): Promise<HasilSingkat<Ringkasan>>;
  ringkasanAntrean(): Promise<HasilSingkat<RingkasanAntreanApi>>;
  keputusan(): Promise<HasilSingkat<KeputusanApi>>;
  invoiceTerlambat(): Promise<HasilSingkat<InvoiceTerlambatApi>>;
}

export function buatKlienBeranda(csrfToken: string): KlienBeranda {
  const v = buatKlienVerifikasi(csrfToken);
  const p = buatKlienPerusahaan(csrfToken);
  const r = buatKlienPemulihan(csrfToken);
  const m = buatKlienMutasi(csrfToken);
  const k = buatKlienRingkasanBeranda(csrfToken);
  return {
    identitas: () => v.antrean(),
    perusahaan: () => p.antrean(),
    pemulihan: (s) => r.antrean(s),
    persetujuan: () => m.persetujuan(),
    ringkasanMutasi: () => m.ringkasan(),
    ringkasanAntrean: () => k.antrean(),
    keputusan: () => k.keputusan(),
    invoiceTerlambat: () => k.invoiceTerlambat(),
  };
}

/** `undefined` = tidak berlaku untuk sub-peran ini; `null` = gagal dimuat (kartu menampilkan pesan, tanpa angka). */
export interface DataAntrean {
  readonly identitas?: RingkasAntrean<ItemAntrean> | null;
  readonly perusahaan?: RingkasAntrean<ItemAntreanPerusahaan> | null;
  readonly pemulihan?: RingkasAntrean<ItemPemulihan> | null;
  /** Label tab pemulihan yang dihitung (tab bawaan sub-peran, K-13). */
  readonly pemulihanTab?: string;
  /**
   * Permintaan pemulihan yang sudah diambil Layanan Pelanggan (`awaiting_verification`, tab "Menunggu verifikasi"), di
   * luar angka tab "Baru" (TD-596). Hanya bila tab bawaan "Baru" dan ringkasan tahap Layanan Pelanggan (`new` +
   * `awaiting_verification`) tersedia: persis = intake dikurangi antrean `corporate_access_recovery_new`; tanpa antrean
   * `new` (API lama), dari daftar tab "Baru" hanya bila halaman pertama lengkap. Selain itu tidak ada (tanpa angka karangan).
   */
  readonly pemulihanDiambil?: number;
  readonly persetujuan?: readonly ItemPersetujuan[] | null;
  readonly mutasi?: Ringkasan | null;
  /** Jumlah persis dan tertua menunggu Persetujuan Keuangan (`work-queue-summary`); tidak ada bila ringkasan gagal. */
  readonly persetujuanRingkas?: { readonly total: number; readonly tertua: string | null };
  /** `undefined` = tidak berlaku untuk sub-peran; `null` = gagal dimuat (kartu tampil galat, Beranda tetap jalan). */
  readonly invoiceLewat?: InvoiceLewatJatuhTempo | null;
  /**
   * Rekanan berintegrasi Terganggu (US-1405 AC2) dari `work-queue-summary`, untuk Super Admin dan Verifikator yang
   * memegang Portal Rekanan. `null` = ringkasan gagal dimuat.
   */
  readonly integrasi?: { readonly total: number; readonly tertua: string | null } | null;
  readonly keputusan?: KeputusanTujuhHari | null;
  /** Waktu data terakhir dimuat (ms epoch, jam peramban): dasar "muat ulang bila lebih tua dari 30 detik". */
  readonly dimuatPada: number | null;
  /**
   * Waktu angka dihitung untuk tampilan "Data diperbarui" (TD-596): `as_of` server dari `work-queue-summary` bila ada dan
   * sah; selain itu jam peramban saat dimuat (sub-peran tanpa ringkasan antrean atau ringkasan gagal).
   */
  readonly waktuData?: number;
  /**
   * `as_of` server dari `work-queue-summary` (ms epoch) bila ada dan sah: dasar lama tunggu kartu Pemulihan akses HR
   * (bo33), supaya "Terlama" tidak bergantung jam peramban. Tidak ada bila ringkasan tidak dimuat, gagal, atau tidak sah.
   */
  readonly asOfServer?: number;
}

export interface NilaiAntrean {
  readonly data: DataAntrean;
  readonly memuat: boolean;
  readonly subPeran: readonly string[];
  /** Email staf (profil `/me`); `null` bila profil gagal dimuat. */
  readonly email: string | null;
  readonly muatUlang: () => void;
}

const KOSONG: NilaiAntrean = { data: { dimuatPada: null }, memuat: false, subPeran: [], email: null, muatUlang: () => undefined };
const Konteks = createContext<NilaiAntrean>(KOSONG);

export function useAntrean(): NilaiAntrean {
  return useContext(Konteks);
}

const punya = (sub: readonly string[], ...peran: string[]) => peran.some((p) => sub.includes(p));

function gabung<T>(daftar: RingkasAntrean<T> | null, s: AntreanApi | undefined): RingkasAntrean<T> | null {
  if (s === undefined) return daftar;
  const jumlah = { total: s.waiting_count, tertua: s.oldest_waiting_since ?? null };
  return daftar === null ? { items: [], hasMore: false, ...jumlah } : { ...daftar, ...jumlah };
}

/**
 * Muat semua ringkasan yang berlaku untuk sub-peran (paralel). Galat per antrean atau per kartu menjadi `null`, bukan
 * angka; ringkasan jumlah yang gagal membuat angka kembali ke batas bawah ("N+"). Endpoint hanya dipanggil untuk
 * sub-peran yang berhak (profil gagal = sub-peran kosong = tidak ada panggilan) dan hanya untuk aplikasi Back Office yang
 * dipegang (CR-063; aplikasi rute endpoint di API Rust `backoffice_apps.rs`): antrean identitas = Aplikasi Pasien,
 * perusahaan/pemulihan/invoice lewat jatuh tempo = Web Korporat, persetujuan dan mutasi = Umum. Ringkasan jumlah antrean
 * dan keputusan tanpa syarat aplikasi (API sudah menyaring per aplikasi).
 */
export async function muatData(
  klien: KlienBeranda,
  sub: readonly string[],
  sekarang: () => number = Date.now,
  aplikasi: readonly string[] = KODE_APLIKASI,
): Promise<DataAntrean> {
  const jadi = <T,>(h: HasilSingkat<T>): T | null => (h.ok ? h.data : null);
  const aman = async <T,>(f: () => Promise<HasilSingkat<T>>): Promise<T | null> => {
    try {
      return jadi(await f());
    } catch {
      return null;
    }
  };
  const pasien = aplikasi.includes("patient_app");
  const korporat = aplikasi.includes("corporate_web");
  const umum = aplikasi.includes("general");
  const integrasi = punya(sub, "Super Admin", "Verifikator") && aplikasi.includes("partner_portal");
  const verifikator = punya(sub, "Verifikator");
  const pemulihan = punya(sub, "Layanan Pelanggan", "Verifikator") && korporat;
  const keuangan = punya(sub, "Keuangan") && umum;
  const persetujuan = punya(sub, "Keuangan", "Super Admin") && umum;
  const invoice = punya(sub, "Keuangan", "Super Admin") && korporat;
  const adaAntrean = punya(sub, "Verifikator", "Layanan Pelanggan", "Keuangan", "Super Admin");
  const adaKeputusan = punya(sub, "Verifikator", "Keuangan", "Super Admin");
  const tab = TAB_ANTREAN.find((t) => t.kunci === tabBawaan(sub)) ?? TAB_ANTREAN[TAB_ANTREAN.length - 1];
  const [a, b, c, d, e, ringkas, kep, inv] = await Promise.all([
    verifikator && pasien ? aman(() => klien.identitas()) : undefined,
    verifikator && korporat ? aman(() => klien.perusahaan()) : undefined,
    pemulihan && tab !== undefined ? aman(() => klien.pemulihan(tab.saringan)) : undefined,
    persetujuan ? aman(() => klien.persetujuan()) : undefined,
    keuangan ? aman(() => klien.ringkasanMutasi()) : undefined,
    adaAntrean ? aman(() => klien.ringkasanAntrean()) : undefined,
    adaKeputusan ? aman(() => klien.keputusan()) : undefined,
    invoice ? aman(() => klien.invoiceTerlambat()) : undefined,
  ]);
  const antrean = (kode: KodeAntrean): AntreanApi | undefined => ringkas?.queues.find((q) => q.queue === kode);
  // TD-596 (KEPUTUSAN usulan bo32/bo33): angka kartu sama dengan isi tab tujuan. Tab "Terverifikasi" = antrean tahap
  // Verifikator (`verified`); tab "Baru" = antrean `corporate_access_recovery_new` (hanya `new`). Keduanya jumlah persis
  // dan tertua dari ringkasan. Selisih intake (`new` + `awaiting_verification`) dikurangi `new` ditampilkan terpisah
  // sebagai permintaan yang sudah diambil. Cadangan bila API belum mengirim antrean `new`: angka dari daftar tab "Baru"
  // (persis bila satu halaman, "20+" bila lebih) dan selisih hanya bila daftar lengkap.
  const intake = tab?.kunci === "new" ? antrean("corporate_access_recovery_intake") : undefined;
  const baru = tab?.kunci === "new" ? antrean("corporate_access_recovery_new") : undefined;
  const kodePemulihan: KodeAntrean | null =
    tab?.kunci === "verified" ? "corporate_access_recovery_approval" : baru === undefined ? null : "corporate_access_recovery_new";
  const diambil =
    intake === undefined
      ? undefined
      : baru !== undefined
        ? Math.max(0, intake.waiting_count - baru.waiting_count)
        : c !== undefined && c !== null && !c.hasMore
          ? Math.max(0, intake.waiting_count - c.items.length)
          : undefined;
  const asOf = ringkas === undefined || ringkas === null ? Number.NaN : Date.parse(ringkas.as_of);
  const dimuat = sekarang();
  const finance = antrean("finance_approval");
  const terganggu = antrean("partner_integration_disrupted");
  return {
    ...(a === undefined ? {} : { identitas: gabung(a, antrean("identity_verification")) }),
    ...(b === undefined ? {} : { perusahaan: gabung(b, antrean("corporate_verification")) }),
    ...(c === undefined ? {} : { pemulihan: gabung(c, kodePemulihan === null ? undefined : antrean(kodePemulihan)), pemulihanTab: tab?.label ?? "", ...(diambil === undefined ? {} : { pemulihanDiambil: diambil }) }),
    ...(d === undefined ? {} : { persetujuan: d }),
    ...(finance === undefined ? {} : { persetujuanRingkas: { total: finance.waiting_count, tertua: finance.oldest_waiting_since ?? null } }),
    ...(e === undefined ? {} : { mutasi: e }),
    ...(kep === undefined ? {} : { keputusan: kep === null ? null : keputusanDariApi(kep) }),
    ...(inv === undefined ? {} : { invoiceLewat: inv === null ? null : invoiceDariApi(inv) }),
    ...(integrasi
      ? { integrasi: ringkas === null || ringkas === undefined ? null : { total: terganggu?.waiting_count ?? 0, tertua: terganggu?.oldest_waiting_since ?? null } }
      : {}),
    dimuatPada: dimuat,
    waktuData: Number.isFinite(asOf) ? asOf : dimuat,
    ...(Number.isFinite(asOf) ? { asOfServer: asOf } : {}),
  };
}

export interface PenyediaAntreanProps {
  readonly csrfToken: string;
  readonly subPeran: readonly string[];
  /**
   * Aplikasi Back Office yang dipegang (CR-063); endpoint aplikasi lain tidak dipanggil. Kerangka selalu mengisinya dari
   * profil; tanpa nilai (test komponen lama) = semua aplikasi. Hanya penghemat panggilan: API Rust tetap menolak.
   */
  readonly aplikasi?: readonly string[];
  readonly email?: string | null;
  /** Hanya untuk test. */
  readonly klien?: KlienBeranda;
  readonly children: ReactNode;
}

/**
 * Dimuat sekali saat kerangka dipasang (kerangka tetap terpasang selama navigasi di dalam aplikasi), dan dimuat ulang
 * oleh Beranda saat dibuka lagi. Tanpa sub-peran yang punya antrean, tidak ada permintaan sama sekali.
 */
export function PenyediaAntrean({ csrfToken, subPeran, aplikasi = KODE_APLIKASI, email = null, klien, children }: PenyediaAntreanProps) {
  const api = useMemo(() => klien ?? buatKlienBeranda(csrfToken), [klien, csrfToken]);
  const [data, setData] = useState<DataAntrean>({ dimuatPada: null });
  const [memuat, setMemuat] = useState(false);
  const kunciPeran = subPeran.join("|");
  const kunciAplikasi = aplikasi.join("|");
  const aktif = useRef(true);
  /** Token muat: hanya pemuatan terbaru yang boleh menulis hasil (muat bersamaan dari kerangka, Beranda, dan keputusan). */
  const urutan = useRef(0);
  const relevan = punya(subPeran, "Verifikator", "Layanan Pelanggan", "Keuangan", "Super Admin");

  const muatUlang = useCallback(() => {
    if (!relevan) return;
    setMemuat(true);
    urutan.current += 1;
    const token = urutan.current;
    void muatData(api, kunciPeran.split("|"), Date.now, kunciAplikasi.split("|")).then((d) => {
      if (!aktif.current || token !== urutan.current) return;
      setData(d);
      setMemuat(false);
    });
  }, [api, kunciPeran, kunciAplikasi, relevan]);

  useEffect(() => {
    aktif.current = true;
    muatUlang();
    return () => {
      aktif.current = false;
      urutan.current += 1;
    };
  }, [muatUlang]);

  const nilai = useMemo(() => ({ data, memuat, subPeran, email, muatUlang }), [data, memuat, subPeran, email, muatUlang]);
  return <Konteks.Provider value={nilai}>{children}</Konteks.Provider>;
}
