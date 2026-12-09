"use client";

import { Alert, Button, Dialog, Icon, PageHeader, Skeleton, TextField } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useMemo, useRef, useState, type SyntheticEvent } from "react";
import { buatKlienGrup, type KlienGrup } from "../../lib/grup/klien.ts";
import { kelasKategoriGrup, ruteGrup } from "../../lib/grup/model.ts";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { useJejakHalaman, type ButirJejakHalaman } from "../JejakHalaman.tsx";
import {
  KODE_PESERTA_SUDAH_DIUBAH,
  buatKlienPeserta,
  type DetailPeserta as Detail,
  type Gagal,
  type GagalPeserta,
  type KlienPeserta,
} from "../../lib/peserta/klien.ts";
import {
  RUTE_DAFTAR_PESERTA,
  RUTE_SESUDAH_HAPUS,
  dariDetail,
  galatKeIsian,
  keIsianUbah,
  periksaAlasan,
  periksaIsian,
  rutePeserta,
  tampilNomorHp,
  type IsianFormPeserta,
  type GalatIsian,
  type NamaIsian,
} from "../../lib/peserta/model.ts";
import { formatTanggal } from "../../lib/pesanan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { IsianPeserta } from "./IsianPeserta.tsx";
import { PilihGrup } from "./PilihGrup.tsx";
import { useSemuaGrup } from "./useSemuaGrup.ts";

export interface DetailPesertaProps {
  readonly csrfToken: string;
  /** ID peserta dari URL (tidak dipercaya; server menjawab 404 untuk ID tidak ada, terhapus, atau milik perusahaan lain). */
  readonly id: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPeserta;
  readonly klienGrup?: KlienGrup;
  readonly arahkan?: (url: string) => void;
}

const arahkanBawaan = (url: string) => {
  window.location.assign(url);
};

const PESERTA: ButirJejakHalaman = { label: "Peserta", href: RUTE_DAFTAR_PESERTA };

/** Nilai opsional di daftar data: kosong tampil "Tidak diisi" (teks, bukan tanda pisah saja). */
const atauTidakDiisi = (v: string | null | undefined): string => (v === null || v === undefined || v === "" ? "Tidak diisi" : v);

/**
 * Detail, ubah, dan hapus satu peserta (CR-051 P2, US-1918 AC7-AC12; KR-33/KR-35 disesuaikan ke tingkat perusahaan).
 * Detail berisi kontak lengkap, jadi dimuat sekali per kunjungan tanpa cache (`no-store`, E-05 di server) dan hanya
 * disimpan di memori halaman (KEPUTUSAN-1422). Tidak ada data akun pasien peserta (AC7, US-1908 AC8).
 * Ubah: formulir yang sama dengan tambah, berisi data tersimpan, dikirim bersama `version` (KEPUTUSAN-1450); `3127`
 * berarti HR lain sudah mengubah data, layar meminta memuat ulang (AC9). Ganda (`3126`) dan validasi (`1001`) tampil
 * per isian tanpa menghapus isian lain (AC4, AC5). Hapus: dialog `alertdialog` dengan alasan wajib 1-500 karakter
 * (ADR-003, KEPUTUSAN-1453); dialog menyebut jumlah pesanan aktif yang memuat peserta
 * (`active_order_count`: Menunggu pembayaran, Lunas-menunggu jadwal, Terjadwal; US-1918 AC10, KEPUTUSAN-1611) dan bahwa
 * pesanan itu tidak berubah (snapshot).
 * Peserta perusahaan lain tampil sama persis dengan yang tidak ada: "Data tidak ditemukan" (AC11, KU-03), termasuk bila
 * 404 baru datang saat memuat ulang, menyimpan, atau menghapus (peserta dihapus HR lain di tengah jalan).
 * Jejak halaman memuat nama peserta, dan di mode ubah "Peserta › {nama} › Ubah data" (KEPUTUSAN-1510).
 */
export function DetailPeserta({ csrfToken, id, klien, klienGrup, arahkan }: DetailPesertaProps) {
  const api = useMemo(() => klien ?? buatKlienPeserta(csrfToken), [klien, csrfToken]);
  const pindah = arahkan ?? arahkanBawaan;
  const apiGrup = useMemo(() => klienGrup ?? buatKlienGrup(csrfToken), [klienGrup, csrfToken]);
  const semuaGrup = useSemuaGrup(apiGrup);
  const [grupIds, setGrupIds] = useState<readonly string[]>([]);
  const [data, setData] = useState<Detail | null>(null);
  const [galatMuat, setGalatMuat] = useState<Gagal | null>(null);
  const [mengubah, setMengubah] = useState(false);
  const [isian, setIsian] = useState<IsianFormPeserta | null>(null);
  const [galatIsian, setGalatIsian] = useState<GalatIsian>({});
  const [galatSimpan, setGalatSimpan] = useState<GagalPeserta | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const [info, setInfo] = useState<string | null>(null);
  const [fokusGalat, setFokusGalat] = useState(0);
  const [hapusTerbuka, setHapusTerbuka] = useState(false);
  const [alasan, setAlasan] = useState("");
  const [galatAlasan, setGalatAlasan] = useState<string | null>(null);
  const [galatHapus, setGalatHapus] = useState<GagalPeserta | null>(null);
  const [sibukHapus, setSibukHapus] = useState(false);
  const form = useRef<HTMLFormElement>(null);
  const pesanInfo = useRef<HTMLDivElement>(null);
  const isianAlasan = useRef<HTMLElement | null>(null);
  const nama = data?.full_name ?? null;

  const batalUbah = useCallback(() => {
    setMengubah(false);
    setIsian(null);
    setGalatIsian({});
    setGalatSimpan(null);
  }, []);

  const jejak = useMemo<readonly ButirJejakHalaman[] | null>(() => {
    if (nama === null) return null;
    if (!mengubah) return [PESERTA, { label: nama }];
    return [PESERTA, { label: nama, href: rutePeserta(id), aksi: batalUbah }, { label: "Ubah data" }];
  }, [nama, mengubah, id, batalUbah]);
  useJejakHalaman(jejak);

  const muat = useCallback(async (): Promise<boolean> => {
    const h = await api.detail(id);
    if (h.ok) {
      setData(h.data);
      setGalatMuat(null);
      return true;
    }
    setGalatMuat(h);
    return false;
  }, [api, id]);

  useEffect(() => {
    void muat();
  }, [muat]);

  useEffect(() => {
    if (fokusGalat === 0) return;
    const el =
      form.current?.querySelector<HTMLElement>('[aria-invalid="true"]') ?? form.current?.querySelector<HTMLElement>("[data-galat-umum]");
    el?.focus();
  }, [fokusGalat]);

  useEffect(() => {
    if (mengubah) form.current?.querySelector<HTMLInputElement>("input")?.focus();
  }, [mengubah]);

  useEffect(() => {
    if (info !== null) pesanInfo.current?.focus();
  }, [info]);

  if (adalahGalatAkses(galatMuat)) return <GalatAkses galat={galatMuat} {...(arahkan === undefined ? {} : { arahkan })} />;
  if (adalahGalatAkses(galatSimpan)) return <GalatAkses galat={galatSimpan} {...(arahkan === undefined ? {} : { arahkan })} />;
  if (adalahGalatAkses(galatHapus)) return <GalatAkses galat={galatHapus} {...(arahkan === undefined ? {} : { arahkan })} />;

  const kembali = (
    <p className="kp-tautan-kembali">
      <Link href={RUTE_DAFTAR_PESERTA} prefetch={false}>
        Kembali ke daftar peserta
      </Link>
    </p>
  );

  const tidakDitemukan = galatMuat?.status === 404 || galatSimpan?.status === 404 || galatHapus?.status === 404;
  if (tidakDitemukan) {
    return (
      <section aria-labelledby="judul-tidak-ditemukan" className="kp-halaman">
        <PageHeader title="Data tidak ditemukan" titleId="judul-tidak-ditemukan" description="Halaman atau data ini tidak tersedia untuk akun Anda." />
        {kembali}
      </section>
    );
  }

  if (data === null) {
    return (
      <section aria-labelledby="judul-detail-peserta" className="kp-halaman">
        <PageHeader title="Detail peserta" titleId="judul-detail-peserta" />
        {galatMuat === null ? (
          <Skeleton lines={4} />
        ) : (
          <Alert variant="danger" title="Data peserta tidak dapat dimuat">
            {galatMuat.pesan}
          </Alert>
        )}
        {kembali}
      </section>
    );
  }

  const mulaiUbah = () => {
    setIsian(dariDetail(data));
    setGrupIds(data.groups.map((g) => g.corporate_participant_group_id));
    setGalatIsian({});
    setGalatSimpan(null);
    setInfo(null);
    setMengubah(true);
  };

  const ubah = (nama: NamaIsian, nilai: string) => {
    setIsian((s) => (s === null ? s : { ...s, [nama]: nilai }));
  };

  const simpan = async (e: SyntheticEvent) => {
    e.preventDefault();
    if (sibuk || isian === null) return;
    const lokal = periksaIsian(isian);
    if (Object.keys(lokal).length > 0) {
      setGalatIsian(lokal);
      setGalatSimpan(null);
      setFokusGalat((n) => n + 1);
      return;
    }
    setSibuk(true);
    const h = await api.ubah(data.corporate_participant_id, keIsianUbah(data.version, isian));
    if (!h.ok) setSibuk(false);
    if (h.ok) {
      // PUT peserta tidak memuat grup: perubahan grup lewat endpoint keanggotaan grup (CR-051 P3), satu per grup yang berubah.
      const awal = data.groups.map((g) => g.corporate_participant_group_id);
      const tambah = grupIds.filter((g) => !awal.includes(g));
      const keluar = awal.filter((g) => !grupIds.includes(g));
      const pid = data.corporate_participant_id;
      let gagalGrup: Gagal | null = null;
      for (const g of tambah) {
        const r = await apiGrup.tambahAnggota(g, [pid]);
        if (!r.ok) gagalGrup ??= r;
      }
      for (const g of keluar) {
        const r = await apiGrup.keluarkanAnggota(g, [pid]);
        if (!r.ok) gagalGrup ??= r;
      }
      if (tambah.length + keluar.length > 0) {
        const segar = await api.detail(pid);
        setData(segar.ok ? segar.data : h.data);
      } else setData(h.data);
      setSibuk(false);
      setMengubah(false);
      setIsian(null);
      setGalatIsian({});
      setGalatSimpan(null);
      setInfo(
        gagalGrup === null
          ? "Perubahan data peserta disimpan."
          : "Data peserta disimpan, tetapi grup belum seluruhnya diperbarui. Periksa grup peserta ini lalu ulangi bila perlu.",
      );
      return;
    }
    setGalatSimpan(h);
    setGalatIsian(galatKeIsian(h.isian));
    setFokusGalat((n) => n + 1);
  };

  const muatUlang = async () => {
    setSibuk(true);
    const berhasil = await muat();
    setSibuk(false);
    if (berhasil) {
      batalUbah();
      setInfo("Data terbaru sudah dimuat. Ulangi perubahan Anda bila masih diperlukan.");
    }
  };

  const bukaHapus = () => {
    setAlasan("");
    setGalatAlasan(null);
    setGalatHapus(null);
    setInfo(null);
    setHapusTerbuka(true);
  };

  const tutupHapus = () => {
    if (sibukHapus) return;
    setHapusTerbuka(false);
  };

  const hapus = async () => {
    if (sibukHapus) return;
    const salah = periksaAlasan(alasan);
    if (salah !== null) {
      setGalatAlasan(salah);
      isianAlasan.current?.focus();
      return;
    }
    setGalatAlasan(null);
    setGalatHapus(null);
    setSibukHapus(true);
    const h = await api.hapus(data.corporate_participant_id, alasan.trim());
    if (h.ok) {
      pindah(RUTE_SESUDAH_HAPUS);
      return;
    }
    setSibukHapus(false);
    if (h.status === 404) {
      setHapusTerbuka(false);
      setGalatHapus(h);
      return;
    }
    const g = h.isian["delete_reason"];
    if (g !== undefined) {
      setGalatAlasan(g);
      isianAlasan.current?.focus();
    } else {
      setGalatHapus(h);
    }
  };

  const konflik = galatSimpan?.kode === KODE_PESERTA_SUDAH_DIUBAH;

  return (
    <section aria-labelledby="judul-detail-peserta" className="kp-halaman">
      <PageHeader
        title={mengubah ? `Ubah data ${data.full_name}` : data.full_name}
        titleId="judul-detail-peserta"
        description={
          mengubah
            ? "Ubah isian yang perlu diperbaiki, lalu simpan perubahan."
            : "Data peserta yang diisi HR perusahaan Anda."
        }
        {...(mengubah
          ? {}
          : {
              actions: (
                <>
                  <Button variant="secondary" onClick={bukaHapus}>
                    <Icon name="delete" />
                    Hapus peserta
                  </Button>
                  <Button onClick={mulaiUbah}>
                    <Icon name="edit" />
                    Ubah data
                  </Button>
                </>
              ),
            })}
      />
      {info === null ? null : (
        <div ref={pesanInfo} tabIndex={-1} className="kp-fokus-pesan">
          <Alert variant="success" title="Berhasil">
            {info}
          </Alert>
        </div>
      )}
      {mengubah && isian !== null ? (
        <section aria-labelledby="judul-ubah-peserta" className="kp-panel kp-form-kolom">
          <h2 id="judul-ubah-peserta">Data peserta</h2>
          <form ref={form} className="kp-form" noValidate aria-labelledby="judul-ubah-peserta" onSubmit={(e) => void simpan(e)}>
            {galatSimpan === null ? null : (
              <div data-galat-umum="" tabIndex={-1} className="kp-fokus-pesan">
                <Alert variant="danger" title={konflik ? "Data sudah diubah HR lain" : "Perubahan belum disimpan"}>
                  {galatSimpan.pesan}
                  {konflik ? (
                    <span className="kp-alert-aksi">
                      <Button variant="secondary" onClick={() => void muatUlang()} loading={sibuk} loadingLabel="Memuat...">
                        Muat ulang data
                      </Button>
                    </span>
                  ) : null}
                </Alert>
              </div>
            )}
            <IsianPeserta isian={isian} galat={galatIsian} ubah={ubah} />
            <PilihGrup semua={semuaGrup} dipilih={grupIds} ubah={setGrupIds} nonaktif={sibuk} />
            <div className="kp-baris-aksi kp-kiri">
              <Button type="submit" loading={sibuk} loadingLabel="Menyimpan...">
                Simpan perubahan
              </Button>
              <Button variant="text" onClick={batalUbah} disabled={sibuk}>
                Batal
              </Button>
            </div>
          </form>
        </section>
      ) : (
        <section aria-labelledby="judul-data-peserta" className="kp-panel kp-form-kolom">
          <h2 id="judul-data-peserta">Data peserta</h2>
          <dl className="kp-profil">
            <dt>Nama lengkap</dt>
            <dd>{data.full_name}</dd>
            <dt>Email</dt>
            <dd>{atauTidakDiisi(data.email)}</dd>
            <dt>Nomor HP</dt>
            <dd className={data.phone === null || data.phone === undefined || data.phone === "" ? undefined : "kp-angka"}>
              {atauTidakDiisi(data.phone === null || data.phone === undefined ? data.phone : tampilNomorHp(data.phone))}
            </dd>
            <dt>Tanggal lahir</dt>
            <dd>{formatTanggal(data.birth_date)}</dd>
            <dt>Nomor induk karyawan</dt>
            <dd>{atauTidakDiisi(data.employee_number)}</dd>
            <dt>Grup</dt>
            <dd>
              {data.groups.length === 0 ? (
                <span className="kp-tanpa-nilai">Belum masuk grup</span>
              ) : (
                <ul className="kp-butir-daftar kp-butir-daftar--rapat" aria-label="Grup peserta">
                  {data.groups.map((g) => (
                    <li key={g.corporate_participant_group_id}>
                      <Link className={`kp-chip kp-chip--tautan ${kelasKategoriGrup(g.name)}`} href={ruteGrup(g.corporate_participant_group_id)} prefetch={false}>
                        {g.name}
                      </Link>
                    </li>
                  ))}
                </ul>
              )}
            </dd>
            <dt>Ditambahkan</dt>
            <dd>{formatWib(data.created_at)}</dd>
            <dt>Terakhir diubah</dt>
            <dd>{formatWib(data.updated_at)}</dd>
          </dl>
          <p className="kp-catatan">Akun aplikasi dan hasil pemeriksaan peserta tidak tampil di member area.</p>
        </section>
      )}
      {/* Tanpa tautan "Kembali ke daftar" kedua: jejak halaman di kepala sudah menautkan ke daftar (KEPUTUSAN-1446). */}
      <Dialog
        open={hapusTerbuka}
        role="alertdialog"
        title={`Hapus ${data.full_name}?`}
        description={
          <>
            Peserta tidak tampil lagi di daftar dan tidak dapat dipilih untuk pesanan baru.{" "}
            {data.active_order_count > 0 ? (
              <>
                <strong data-pesanan-aktif="">Peserta ini ada di {String(data.active_order_count)} pesanan aktif.</strong> Pesanan itu tidak berubah:
                data peserta di dalamnya tetap seperti saat pesanan dikonfirmasi.
              </>
            ) : (
              "Tidak ada pesanan aktif yang memuat peserta ini. Pesanan yang sudah dikonfirmasi tidak berubah."
            )}
          </>
        }
        dismissible={!sibukHapus}
        onClose={tutupHapus}
        initialFocusRef={isianAlasan}
        actions={
          <>
            <Button variant="secondary" onClick={tutupHapus} disabled={sibukHapus}>
              Batal
            </Button>
            <Button variant="destructive" loading={sibukHapus} loadingLabel="Menghapus..." onClick={() => void hapus()}>
              Hapus peserta
            </Button>
          </>
        }
      >
        <div
          ref={(el) => {
            isianAlasan.current = el?.querySelector("input") ?? null;
          }}
        >
          <TextField
            label="Alasan penghapusan"
            name="delete_reason"
            autoComplete="off"
            required
            hint="Wajib, paling banyak 500 karakter. Misalnya: karyawan sudah tidak bekerja di perusahaan."
            value={alasan}
            onChange={(e) => {
              setAlasan(e.target.value);
            }}
            {...(galatAlasan === null ? {} : { error: galatAlasan })}
          />
        </div>
        {galatHapus === null ? null : (
          <Alert variant="danger" title="Peserta belum dihapus">
            {galatHapus.pesan}
          </Alert>
        )}
      </Dialog>
    </section>
  );
}
