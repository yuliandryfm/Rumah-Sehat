"use client";

import { Alert, Button, PageHeader } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useRef, useState, type SyntheticEvent } from "react";
import { buatKlienGrup, type KlienGrup } from "../../lib/grup/klien.ts";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { KODE_ID_SUDAH_DIPAKAI, buatKlienPeserta, type GagalPeserta, type KlienPeserta } from "../../lib/peserta/klien.ts";
import {
  ISIAN_KOSONG,
  RUTE_DAFTAR_PESERTA,
  galatKeIsian,
  keIsianTambah,
  periksaIsian,
  rutePeserta,
  type IsianFormPeserta,
  type GalatIsian,
  type NamaIsian,
} from "../../lib/peserta/model.ts";
import { uuidv7 } from "../../lib/uuidv7.ts";
import { IsianPeserta } from "./IsianPeserta.tsx";
import { PilihGrup } from "./PilihGrup.tsx";
import { useSemuaGrup } from "./useSemuaGrup.ts";

export interface TambahPesertaProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPeserta;
  readonly klienGrup?: KlienGrup;
  readonly arahkan?: (url: string) => void;
  readonly buatId?: () => string;
}

interface Tersimpan {
  readonly id: string;
  readonly nama: string;
}

/**
 * Tambah peserta (CR-051 P2, US-1918 AC3-AC6, AC13; KR-33 disesuaikan ke tingkat perusahaan). Formulir satu peserta;
 * tombol "Simpan peserta" tidak pernah dinonaktifkan untuk validasi (KEPUTUSAN-168, KEPUTUSAN-1440): menekannya dengan
 * isian salah menampilkan galat per isian dan memindah fokus ke isian salah pertama, tanpa permintaan ke server.
 * Idempotensi (KU-05): satu `corporate_participant_id` UUIDv7 per formulir, dipakai ulang untuk setiap kiriman sampai
 * berhasil, sehingga kiriman ganda atau ulang setelah jaringan putus tidak membuat dua peserta (KEPUTUSAN-1481).
 * Sesudah berhasil, formulir dikosongkan dengan ID baru untuk peserta berikutnya, dan pemberitahuan menautkan detail
 * peserta yang baru disimpan (KEPUTUSAN-1480). Galat server per isian (`1001`, `3126` ganda) ditampilkan di isiannya;
 * isian yang benar tidak hilang (AC4).
 */
export function TambahPeserta({ csrfToken, klien, klienGrup, arahkan, buatId = uuidv7 }: TambahPesertaProps) {
  const api = useMemo(() => klien ?? buatKlienPeserta(csrfToken), [klien, csrfToken]);
  const apiGrup = useMemo(() => klienGrup ?? buatKlienGrup(csrfToken), [klienGrup, csrfToken]);
  const semuaGrup = useSemuaGrup(apiGrup);
  const [grupIds, setGrupIds] = useState<readonly string[]>([]);
  const [id, setId] = useState(buatId);
  const [isian, setIsian] = useState<IsianFormPeserta>(ISIAN_KOSONG);
  const [galatIsian, setGalatIsian] = useState<GalatIsian>({});
  const [galat, setGalat] = useState<GagalPeserta | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const [tersimpan, setTersimpan] = useState<Tersimpan | null>(null);
  // Naik setiap kali galat ditampilkan: fokus pindah ke isian galat pertama (DG §5.3) atau ke pesan umum.
  const [fokusGalat, setFokusGalat] = useState(0);
  const form = useRef<HTMLFormElement>(null);
  const pesanSukses = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (fokusGalat === 0) return;
    const el = form.current?.querySelector<HTMLElement>('[aria-invalid="true"]') ?? form.current?.querySelector<HTMLElement>("[data-galat-umum]");
    el?.focus();
  }, [fokusGalat]);

  useEffect(() => {
    if (tersimpan !== null) pesanSukses.current?.focus();
  }, [tersimpan]);

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  const ubah = (nama: NamaIsian, nilai: string) => {
    setIsian((s) => ({ ...s, [nama]: nilai }));
  };

  const simpan = async (e: SyntheticEvent) => {
    e.preventDefault();
    if (sibuk) return;
    setTersimpan(null);
    const lokal = periksaIsian(isian);
    if (Object.keys(lokal).length > 0) {
      setGalatIsian(lokal);
      setGalat(null);
      setFokusGalat((n) => n + 1);
      return;
    }
    setSibuk(true);
    const h = await api.tambah(keIsianTambah(id, isian, grupIds));
    setSibuk(false);
    if (h.ok) {
      setTersimpan({ id: h.data.peserta.corporate_participant_id, nama: h.data.peserta.full_name });
      setIsian(ISIAN_KOSONG);
      setGrupIds([]);
      setGalatIsian({});
      setGalat(null);
      setId(buatId());
      return;
    }
    // `3006`: ID formulir ini sudah dipakai kiriman sebelumnya yang tersimpan dengan data lain (jawabannya tidak sampai
    // ke layar). Pesan meminta HR memeriksa daftar; ID diganti supaya kiriman berikutnya yang disengaja dapat diproses,
    // dan ganda tetap dicegah keunikan email/nomor HP/nomor induk (`3126`).
    if (h.kode === KODE_ID_SUDAH_DIPAKAI) setId(buatId());
    // 404 pada tambah hanya berasal dari `group_ids`: satu grup tidak ada, terhapus, atau milik perusahaan lain.
    setGalat(h.status === 404 ? { ...h, pesan: "Salah satu grup yang dipilih tidak ditemukan atau sudah dihapus. Muat ulang halaman, lalu pilih grup lagi." } : h);
    setGalatIsian(galatKeIsian(h.isian));
    setFokusGalat((n) => n + 1);
  };

  return (
    <section aria-labelledby="judul-tambah-peserta" className="kp-halaman">
      <PageHeader
        title="Tambah peserta"
        titleId="judul-tambah-peserta"
        description="Isi data satu karyawan. Data ini dipakai saat Anda memilih peserta untuk pesanan."
      />
      {tersimpan === null ? null : (
        <div ref={pesanSukses} tabIndex={-1} className="kp-fokus-pesan">
          <Alert variant="success" title="Peserta disimpan">
            {tersimpan.nama} sudah masuk daftar peserta.{" "}
            <Link href={rutePeserta(tersimpan.id)} prefetch={false}>
              Lihat data {tersimpan.nama}
            </Link>{" "}
            atau isi formulir di bawah untuk menambah peserta lain.
          </Alert>
        </div>
      )}
      <div className="kp-panel kp-form-kolom">
        <form ref={form} className="kp-form" noValidate aria-labelledby="judul-tambah-peserta" onSubmit={(e) => void simpan(e)}>
          {galat === null ? null : (
            <div data-galat-umum="" tabIndex={-1} className="kp-fokus-pesan">
              <Alert variant="danger" title="Peserta belum disimpan">
                {galat.pesan}
              </Alert>
            </div>
          )}
          <IsianPeserta isian={isian} galat={galatIsian} ubah={ubah} />
          <PilihGrup semua={semuaGrup} dipilih={grupIds} ubah={setGrupIds} nonaktif={sibuk} />
          <div className="kp-baris-aksi kp-kiri">
            <Button type="submit" loading={sibuk} loadingLabel="Menyimpan...">
              Simpan peserta
            </Button>
            <Link className="rs-btn rs-btn--text" href={RUTE_DAFTAR_PESERTA} prefetch={false}>
              Kembali ke daftar peserta
            </Link>
          </div>
        </form>
      </div>
    </section>
  );
}
