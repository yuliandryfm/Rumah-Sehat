"use client";

import { Alert, Badge, Button, Card, Icon, RingkasPonsel } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { buatKlienCms, type Gagal, type KlienCms } from "../../lib/cms/klien.ts";
import {
  LABEL_HALAMAN,
  LABEL_JENIS,
  LABEL_KANAL,
  LABEL_STATUS,
  NADA_STATUS,
  URUTAN_HALAMAN,
  URUTAN_JENIS,
  URUTAN_KANAL,
  URUTAN_STATUS,
  bolehDihapus,
  bolehDiubah,
  formatWaktu,
  type HalamanSitus,
  type JenisKonten,
  type Kanal,
  type Konten,
  type StatusTampil,
} from "../../lib/cms/model.ts";
import { DialogAlasan, TANPA_GALAT_HAPUS, pisahGalatHapus, type GalatHapus } from "./DialogAlasan.tsx";
import { LayarTanpaAkses } from "./LayarTanpaAkses.tsx";
import { Halaman } from "../Halaman.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DaftarKontenProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienCms;
}

function Pilihan<T extends string>({
  label,
  nilai,
  opsi,
  semua,
  onUbah,
}: {
  label: string;
  nilai: T | "";
  opsi: readonly { v: T; l: string }[];
  semua: string;
  onUbah: (v: T | "") => void;
}) {
  const id = useId();
  return (
    <div className="rs-field bo-filter">
      <label className="rs-field__label" htmlFor={id}>
        {label}
      </label>
      <select id={id} className="rs-field__input" value={nilai} onChange={(e) => { onUbah(e.target.value as T | ""); }}>
        <option value="">{semua}</option>
        {opsi.map((o) => (
          <option key={o.v} value={o.v}>
            {o.l}
          </option>
        ))}
      </select>
    </div>
  );
}

/** Layar daftar konten (D-C07 butir 1, wireframe C14 layar 1): filter, hapus dengan alasan, pulihkan. */
export function DaftarKonten({ csrfToken, klien }: DaftarKontenProps) {
  const api = useMemo(() => klien ?? buatKlienCms(csrfToken), [klien, csrfToken]);
  const [kanal, setKanal] = useState<Kanal | "">("");
  const [status, setStatus] = useState<StatusTampil | "">("");
  const [halaman, setHalaman] = useState<HalamanSitus | "">("");
  const [jenis, setJenis] = useState<JenisKonten | "">("");
  const [item, setItem] = useState<readonly Konten[] | null>(null);
  const [berikut, setBerikut] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  // Judul disimpan saat dialog dibuka: 404/409 memuat ulang daftar dan barisnya bisa hilang (bo35).
  const [sasaranHapus, setSasaranHapus] = useState<{ readonly id: string; readonly judul: string } | null>(null);
  const [galatHapus, setGalatHapus] = useState<GalatHapus>(TANPA_GALAT_HAPUS);
  // Sasaran dialog hapus yang sedang terbuka: balasan kiriman lama tidak boleh menempel di dialog konten lain (review bo36).
  const sasaranHapusAktif = useRef<string | null>(null);
  const [sibuk, setSibuk] = useState(false);
  // Ponsel (TD-2506): empat filter dilipat di balik satu tombol supaya daftar langsung terlihat; desktop selalu terbuka.
  const [filterTerbuka, setFilterTerbuka] = useState(false);
  const idFilter = useId();

  const muat = useCallback(
    async (cursor?: string) => {
      const h = await api.daftar({
        ...(status === "" ? {} : { status }),
        ...(kanal === "" ? {} : { channel: kanal }),
        ...(halaman === "" ? {} : { site_page: halaman }),
        ...(jenis === "" ? {} : { content_type: jenis }),
        ...(cursor === undefined ? {} : { cursor }),
      });
      if (!h.ok) {
        setGalat(h);
        setItem(null);
        return;
      }
      setGalat(null);
      setItem((lama) => (cursor === undefined || lama === null ? h.data.items : [...lama, ...h.data.items]));
      setBerikut(h.data.hasMore ? h.data.nextCursor : null);
    },
    [api, status, kanal, halaman, jenis],
  );

  useEffect(() => {
    setItem(null);
    void muat();
  }, [muat]);

  if (galat?.status === 403) return <LayarTanpaAkses />;

  const hapus = async (alasan: string) => {
    if (sasaranHapus === null) return;
    const id = sasaranHapus.id;
    setSibuk(true);
    setGalatHapus(TANPA_GALAT_HAPUS);
    const h = await api.hapus(id, alasan);
    setSibuk(false);
    if (!h.ok) {
      if (sasaranHapusAktif.current !== id) return;
      // Galat hapus tampil di dalam dialog (alasan tetap); konten yang sudah berubah (404/409) memuat ulang daftar.
      setGalatHapus(pisahGalatHapus(h));
      if (h.status === 404 || h.status === 409) await muat();
      return;
    }
    if (sasaranHapusAktif.current === id) {
      sasaranHapusAktif.current = null;
      setSasaranHapus(null);
    }
    setInfo("Konten dihapus. Konten dapat dipulihkan dari filter Terhapus.");
    await muat();
  };

  const pulihkan = async (id: string) => {
    setSibuk(true);
    const h = await api.pulihkan(id);
    setSibuk(false);
    if (!h.ok) {
      setGalat(h);
      return;
    }
    // Pemulihan hanya membersihkan penanda hapus (ADR-003): konten yang tadinya tayang langsung tampil lagi, jadi
    // status hasilnya disebut agar admin tahu konten sudah kembali di kanalnya.
    setInfo(
      h.data.display_status === "live"
        ? "Konten dipulihkan dan kembali tayang di kanalnya."
        : `Konten dipulihkan dengan status ${LABEL_STATUS[h.data.display_status]}.`,
    );
    await muat();
  };

  const terhapus = status === "deleted";
  const filterAktif = [
    kanal === "" ? null : `Kanal: ${LABEL_KANAL[kanal]}`,
    status === "" ? null : `Status: ${LABEL_STATUS[status]}`,
    halaman === "" ? null : `Halaman situs: ${LABEL_HALAMAN[halaman]}`,
    jenis === "" ? null : `Jenis: ${LABEL_JENIS[jenis]}`,
  ].filter((f): f is string => f !== null);

  return (
    <Halaman
      judul="Daftar konten"
      samping={
        <Link className="rs-btn rs-btn--primary" href="/konten/baru">
          <Icon name="add" size={18} />
          Buat konten
        </Link>
      }
    >
      <p className="bo-bantu">Promo hanya informasi dan tidak mengubah harga di aplikasi maupun katalog korporat.</p>
      <button
        type="button"
        className="bo-filter-lipat"
        aria-expanded={filterTerbuka}
        aria-controls={idFilter}
        onClick={() => { setFilterTerbuka((b) => !b); }}
      >
        <span className="bo-filter-lipat__teks">
          <strong>Filter</strong>
          <span className="bo-sub">{filterAktif.length === 0 ? "Semua konten" : filterAktif.join(" · ")}</span>
        </span>
        <Icon name="chevron_right" size={20} className="bo-filter-lipat__panah" />
      </button>
      <div id={idFilter} className="bo-filter-baris bo-filter-baris--lipat" data-terbuka={filterTerbuka ? "" : undefined} role="group" aria-label="Saring konten">
        <Pilihan label="Kanal" nilai={kanal} semua="Semua" opsi={URUTAN_KANAL.map((v) => ({ v, l: LABEL_KANAL[v] }))} onUbah={setKanal} />
        <Pilihan label="Status" nilai={status} semua="Semua" opsi={URUTAN_STATUS.map((v) => ({ v, l: LABEL_STATUS[v] }))} onUbah={setStatus} />
        <Pilihan label="Halaman situs" nilai={halaman} semua="Semua" opsi={URUTAN_HALAMAN.map((v) => ({ v, l: LABEL_HALAMAN[v] }))} onUbah={setHalaman} />
        <Pilihan label="Jenis" nilai={jenis} semua="Semua" opsi={URUTAN_JENIS.map((v) => ({ v, l: LABEL_JENIS[v] }))} onUbah={setJenis} />
      </div>
      {info === null ? null : (
        <Alert variant="success" title={info} />
      )}
      {galat === null ? null : (
        <Alert variant="danger" title="Tindakan gagal">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {sasaranHapus === null ? null : (
        <DialogAlasan
          key={sasaranHapus.id}
          judul={`Hapus konten "${sasaranHapus.judul}"?`}
          penjelasan="Konten tidak tampil lagi di kanal terpilih dan dapat dipulihkan dari filter Terhapus. Tindakan ini dicatat."
          labelAksi="Hapus"
          sibuk={sibuk}
          galat={galatHapus.umum}
          judulGalat="Konten belum dihapus"
          galatIsian={galatHapus.isian}
          onBatal={() => {
            sasaranHapusAktif.current = null;
            setSasaranHapus(null);
            setGalatHapus(TANPA_GALAT_HAPUS);
          }}
          onKirim={(a) => void hapus(a)}
        />
      )}
      {item === null && galat === null ? (
        <Card loading aria-label="Memuat daftar konten" />
      ) : item !== null && item.length === 0 ? (
        <Card>
          <h2>Tidak ada konten</h2>
          <p>Belum ada konten untuk filter ini.</p>
        </Card>
      ) : item === null ? null : (
        <div className="bo-tabel-bungkus">
          {/* Ponsel (TD-1542): daftar aktif memakai varian aksi-bawah (Ubah/Lihat dan Hapus satu baris penuh); daftar
              Terhapus cukup varian dasar karena aksinya satu tombol. */}
          <table className={terhapus ? "bo-tabel rs-tabel-ringkas" : "bo-tabel rs-tabel-ringkas rs-tabel-ringkas--aksi-bawah"}>
            <caption className="bo-sr">Daftar konten</caption>
            <thead>
              {terhapus ? (
                <tr>
                  <th scope="col">Judul</th>
                  <th scope="col" className="rs-kol-lebar">
                    Dihapus
                  </th>
                  <th scope="col" className="rs-kol-lebar">
                    Alasan
                  </th>
                  <th scope="col">Aksi</th>
                </tr>
              ) : (
                <tr>
                  <th scope="col">Judul</th>
                  <th scope="col" className="rs-kol-lebar">
                    Jenis
                  </th>
                  <th scope="col" className="rs-kol-lebar">
                    Kanal
                  </th>
                  <th scope="col" className="rs-kol-lebar">
                    Halaman situs
                  </th>
                  <th scope="col">Status</th>
                  <th scope="col" className="rs-kol-lebar">
                    Tayang sejak
                  </th>
                  <th scope="col">Aksi</th>
                </tr>
              )}
            </thead>
            <tbody>
              {item.map((k) => {
                const halamanSitus = k.site_page === null || k.site_page === undefined ? "-" : LABEL_HALAMAN[k.site_page];
                return terhapus ? (
                  <tr key={k.content_id}>
                    <th scope="row" className="rs-sel-utama">
                      {k.title}
                      <RingkasPonsel
                        butir={[
                          { label: "Dihapus", nilai: formatWaktu(k.deleted_at), penuh: true },
                          { label: "Alasan", nilai: k.delete_reason ?? "-", penuh: true },
                        ]}
                      />
                    </th>
                    <td className="rs-kol-lebar">{formatWaktu(k.deleted_at)}</td>
                    <td className="rs-kol-lebar">{k.delete_reason ?? "-"}</td>
                    <td>
                      <Button variant="secondary" disabled={sibuk} onClick={() => void pulihkan(k.content_id)}>
                        Pulihkan
                      </Button>
                    </td>
                  </tr>
                ) : (
                  <tr key={k.content_id}>
                    <th scope="row" className="rs-sel-utama">
                      {k.title}
                      <RingkasPonsel
                        butir={[
                          { label: "Jenis", nilai: LABEL_JENIS[k.content_type] },
                          { label: "Kanal", nilai: LABEL_KANAL[k.channel] },
                          { label: "Halaman situs", nilai: halamanSitus, penuh: true },
                          { label: "Tayang sejak", nilai: formatWaktu(k.publish_start_at), penuh: true },
                        ]}
                      />
                    </th>
                    <td className="rs-kol-lebar">{LABEL_JENIS[k.content_type]}</td>
                    <td className="rs-kol-lebar">{LABEL_KANAL[k.channel]}</td>
                    <td className="rs-kol-lebar">{halamanSitus}</td>
                    <td className="rs-sel-status">
                      <Badge tone={NADA_STATUS[k.display_status]}>{LABEL_STATUS[k.display_status]}</Badge>
                    </td>
                    <td className="rs-kol-lebar">{formatWaktu(k.publish_start_at)}</td>
                    <td className="rs-sel-aksi">
                      <div className="bo-aksi">
                        <Link href={`/konten/${k.content_id}`} className="rs-btn rs-btn--secondary">
                          {bolehDiubah(k) ? "Ubah" : "Lihat"}
                        </Link>
                        {bolehDihapus(k) ? (
                          <Button
                            variant="text"
                            onClick={() => {
                              sasaranHapusAktif.current = k.content_id;
                              setGalatHapus(TANPA_GALAT_HAPUS);
                              setSasaranHapus({ id: k.content_id, judul: k.title });
                            }}
                          >
                            Hapus
                          </Button>
                        ) : null}
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          {berikut === null ? null : (
            <Button variant="secondary" onClick={() => void muat(berikut)}>
              Muat lebih banyak
            </Button>
          )}
        </div>
      )}
    </Halaman>
  );
}
