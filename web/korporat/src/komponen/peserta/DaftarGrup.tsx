"use client";

import {
  Alert,
  Button,
  ChevronCell,
  ChevronHeader,
  ClickableRow,
  DataTable,
  EmptyState,
  Icon,
  PageHeader,
  Skeleton,
} from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useMemo, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { buatKlienGrup, type Gagal, type Grup, type KlienGrup } from "../../lib/grup/klien.ts";
import { kelasKategoriGrup, ruteGrup } from "../../lib/grup/model.ts";
import { RUTE_TAMBAH_PESERTA } from "../../lib/peserta/model.ts";
import { uuidv7 } from "../../lib/uuidv7.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { DialogNamaGrup } from "./DialogNamaGrup.tsx";
import { TabPeserta } from "./TabPeserta.tsx";
import { KepalaHero } from "../KepalaHero.tsx";

export interface DaftarGrupProps {
  readonly csrfToken: string;
  /** Tampilkan pemberitahuan "grup dihapus" (datang dari detail grup setelah hapus). */
  readonly dihapus?: boolean;
  /** Hanya untuk test. */
  readonly klien?: KlienGrup;
  readonly arahkan?: (url: string) => void;
  readonly buatId?: () => string;
}

const arahkanBawaan = (url: string) => {
  window.location.assign(url);
};

/**
 * Daftar grup peserta (CR-051 P3, US-1919 AC1; mockup disetujui): tab "Grup" di menu Peserta, tabel nama grup, jumlah
 * anggota, dan waktu terakhir diubah (WIB), seluruh baris ke detail grup. Kosong: "Belum ada grup" dengan "Buat grup".
 * Sesudah membuat grup, HR dibawa ke detail grup untuk menambah anggota. Perusahaan yang belum Aktif dijawab 403 dan
 * tampil sebagai layar akses (AC11). Isolasi data perusahaan ditegakkan API (ADR-028), bukan layar ini.
 */
export function DaftarGrup({ csrfToken, dihapus = false, klien, arahkan, buatId = uuidv7 }: DaftarGrupProps) {
  const api = useMemo(() => klien ?? buatKlienGrup(csrfToken), [klien, csrfToken]);
  const pindah = arahkan ?? arahkanBawaan;
  const [butir, setButir] = useState<readonly Grup[] | null>(null);
  const [lanjut, setLanjut] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [galatLanjut, setGalatLanjut] = useState<Gagal | null>(null);
  const [memuat, setMemuat] = useState(false);
  const [buka, setBuka] = useState(false);
  const [idBaru, setIdBaru] = useState(buatId);

  useEffect(() => {
    const batal = { nilai: false };
    void (async () => {
      const h = await api.daftar();
      if (batal.nilai) return;
      if (h.ok) {
        setGalat(null);
        setButir(h.data.items);
        setLanjut(h.data.hasMore ? h.data.nextCursor : null);
      } else {
        setGalat(h);
        setButir(null);
      }
    })();
    return () => {
      batal.nilai = true;
    };
  }, [api]);

  const muatLagi = useCallback(async () => {
    if (lanjut === null || memuat) return;
    setMemuat(true);
    setGalatLanjut(null);
    const h = await api.daftar({ cursor: lanjut });
    setMemuat(false);
    if (h.ok) {
      setButir((lama) => [...(lama ?? []), ...h.data.items]);
      setLanjut(h.data.hasMore ? h.data.nextCursor : null);
    } else if (adalahGalatAkses(h)) setGalat(h);
    else setGalatLanjut(h);
  }, [api, lanjut, memuat]);

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  const bukaBuat = () => {
    setIdBaru(buatId());
    setBuka(true);
  };

  const tombolBuat = (
    <Button onClick={bukaBuat}>
      <Icon name="add" />
      Buat grup
    </Button>
  );

  return (
    <section aria-labelledby="judul-grup" className="kp-halaman">
      <KepalaHero ilustrasi="peserta">
        <PageHeader
          title="Peserta"
          titleId="judul-grup"
          description="Data karyawan yang dapat Anda ikutkan dalam pesanan. Hasil pemeriksaan peserta tidak pernah tampil di sini."
          actions={
            <Link className="rs-btn rs-btn--primary" href={RUTE_TAMBAH_PESERTA} prefetch={false}>
              <Icon name="add" />
              Tambah peserta
            </Link>
          }
        />
      </KepalaHero>
      <TabPeserta aktif="grup" />
      {dihapus ? (
        <Alert variant="success" title="Grup dihapus">
          Grup tidak tampil lagi dan tidak dapat dipilih untuk pesanan baru. Pesertanya tetap ada di daftar peserta.
        </Alert>
      ) : null}
      <div className="kp-panel kp-panel--tabel">
        <div className="kp-toolbar kp-toolbar--judul">
          <h2 className="kp-judul-panel">Grup peserta</h2>
          <p className="kp-kecil kp-tanpa-nilai kp-grow">Dipakai saat membuat pesanan: pilih grup, tanpa memilih karyawan satu per satu.</p>
          {butir !== null && butir.length > 0 ? tombolBuat : null}
        </div>
        {galat === null ? null : (
          <div className="kp-panel__isi">
            <Alert variant="danger" title="Daftar grup tidak dapat dimuat">
              {galat.pesan}
            </Alert>
          </div>
        )}
        {butir === null && galat === null ? (
          <div className="kp-panel__isi">
            <Skeleton lines={4} />
          </div>
        ) : null}
        {butir !== null && butir.length === 0 ? (
          <EmptyState
            title="Belum ada grup"
            titleId="judul-grup-kosong"
            icon="group"
            description="Kelompokkan karyawan, misalnya per lokasi kerja atau divisi, lalu pilih grupnya saat membuat pesanan. Satu karyawan boleh masuk beberapa grup."
            action={<Button onClick={bukaBuat}>Buat grup</Button>}
          />
        ) : null}
        {butir !== null && butir.length > 0 ? (
          <DataTable framed={false} className="rs-tabel-ringkas kp-tabel-ringkas" caption="Grup peserta perusahaan Anda, urut nama">
            <thead>
              <tr>
                <th scope="col">Nama grup</th>
                <th scope="col" className="rs-kol-lebar">
                  Anggota
                </th>
                <th scope="col" className="rs-kol-lebar">
                  Terakhir diubah
                </th>
                <ChevronHeader />
              </tr>
            </thead>
            <tbody>
              {butir.map((g) => (
                <ClickableRow key={g.corporate_participant_group_id}>
                  <td>
                    <span className="kp-nama-ava">
                      <span className={`kp-titik-grup ${kelasKategoriGrup(g.name)}`} aria-hidden="true">
                        <Icon name="group" size={16} />
                      </span>
                      <Link className="kp-tautan-nama" href={ruteGrup(g.corporate_participant_group_id)} prefetch={false} data-row-link="">
                        {g.name}
                      </Link>
                    </span>
                    {/* Ponsel (TD-1140, KEPUTUSAN-2220): anggota dan waktu ubah berlabel di bawah nama grup. */}
                    <dl className="rs-ringkas-ponsel">
                      <div>
                        <dt>Anggota</dt>
                        <dd className="kp-angka">{g.member_count} peserta</dd>
                      </div>
                      <div className="rs-ringkas-ponsel__penuh">
                        <dt>Terakhir diubah</dt>
                        <dd className="kp-angka">{formatWib(g.updated_at)}</dd>
                      </div>
                    </dl>
                  </td>
                  <td className="kp-angka rs-kol-lebar">{g.member_count} peserta</td>
                  <td className="kp-angka rs-kol-lebar">{formatWib(g.updated_at)}</td>
                  <ChevronCell />
                </ClickableRow>
              ))}
            </tbody>
          </DataTable>
        ) : null}
        {butir !== null && butir.length > 0 ? (
          <p className="kp-kecil kp-tanpa-nilai kp-panel__isi">Satu karyawan boleh masuk beberapa grup; saat memesan ia tetap dihitung sekali.</p>
        ) : null}
      </div>
      {galatLanjut === null ? null : (
        <Alert variant="danger" title="Grup berikutnya tidak dapat dimuat">
          {galatLanjut.pesan}
        </Alert>
      )}
      {lanjut === null ? null : (
        <p className="kp-baris-aksi">
          <Button variant="secondary" onClick={() => void muatLagi()} loading={memuat} loadingLabel="Memuat...">
            Muat lebih banyak
          </Button>
        </p>
      )}
      <DialogNamaGrup
        buka={buka}
        judul="Buat grup"
        tombol="Buat grup"
        namaAwal=""
        simpan={(nama) => api.buat(idBaru, nama)}
        tutup={() => {
          setBuka(false);
        }}
        berhasil={(g) => {
          pindah(ruteGrup(g.corporate_participant_group_id));
        }}
        galatLain={(g) => {
          setBuka(false);
          setGalat(g);
        }}
      />
    </section>
  );
}
