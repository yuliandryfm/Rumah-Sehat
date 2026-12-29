"use client";

import { RC } from "@rs/api-client";
import { Alert, Badge, Button, Card, StatTile, RingkasPonsel } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useId, useMemo, useRef, useState, type SyntheticEvent } from "react";
import { buatKlienHakSubjek, type Gagal, type KlienHakSubjek, type Saringan } from "../../lib/hak-subjek/klien.ts";
import {
  LABEL_JENIS,
  LABEL_STATUS,
  LABEL_TANDA,
  NADA_STATUS,
  NADA_TANDA,
  PILIHAN_STATUS,
  URUTAN_JENIS,
  formatSisa,
  formatWib,
  nomorSah,
  type AngkaAntrean,
  type ItemPermintaan,
  type JenisPermintaan,
  type KelompokStatus,
  type TandaBatas,
} from "../../lib/hak-subjek/model.ts";
import { Halaman } from "../Halaman.tsx";
import { LayarTanpaAksesHakSubjek } from "./LayarTanpaAksesHakSubjek.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface AntreanHakSubjekProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienHakSubjek;
}

type Tanda = Exclude<TandaBatas, "closed">;

const PILIHAN_TANDA: readonly { readonly nilai: Tanda; readonly label: string }[] = [
  { nilai: "urgent", label: "Mendesak (sisa 12 jam atau kurang)" },
  { nilai: "overdue", label: "Lewat batas" },
  { nilai: "on_track", label: "Sesuai jadwal" },
];

function terbuka(s: KelompokStatus): boolean {
  return s === "open" || s === "received" || s === "in_progress";
}

/**
 * Antrean permintaan hak subjek data untuk Petugas PDP (US-1603 AC1, AC2): yang belum selesai diurutkan dari batas
 * waktu terdekat, masing-masing dengan sisa waktu menuju batas 3 x 24 jam dan tanda Mendesak atau Lewat batas. Daftar
 * tidak memuat keterangan pemohon; detail (dicatat E-05 di server) hanya dibuka lewat tombol "Buka".
 */
export function AntreanHakSubjek({ csrfToken, klien }: AntreanHakSubjekProps) {
  const api = useMemo(() => klien ?? buatKlienHakSubjek(csrfToken), [klien, csrfToken]);
  const [status, setStatus] = useState<KelompokStatus>("open");
  const [tanda, setTanda] = useState<Tanda | "">("");
  const [jenis, setJenis] = useState<JenisPermintaan | "">("");
  const [nomor, setNomor] = useState("");
  const [nomorAktif, setNomorAktif] = useState("");
  const [galatNomor, setGalatNomor] = useState<string | null>(null);
  const [item, setItem] = useState<readonly ItemPermintaan[] | null>(null);
  const [angka, setAngka] = useState<AngkaAntrean | null>(null);
  const [berikut, setBerikut] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const idStatus = useId();
  const idTanda = useId();
  const idJenis = useId();
  const idNomor = useId();
  /** Nomor permintaan terakhir: jawaban yang datang terlambat (saringan sudah berganti) dibuang. */
  const urutan = useRef(0);

  const saringan = useMemo<Saringan>(
    () => ({
      status,
      ...(tanda === "" || !terbuka(status) ? {} : { urgency: tanda }),
      ...(jenis === "" ? {} : { requestType: jenis }),
      ...(nomorAktif === "" ? {} : { requestNumber: nomorAktif }),
    }),
    [status, tanda, jenis, nomorAktif],
  );

  const muat = useCallback(
    async (s: Saringan, cursor?: string) => {
      const n = cursor === undefined ? ++urutan.current : urutan.current;
      const h = await api.antrean(s, cursor);
      if (n !== urutan.current) return;
      if (!h.ok) {
        setGalat(h);
        if (cursor === undefined) setItem(null);
        return;
      }
      setGalat(null);
      setItem((lama) => (cursor === undefined || lama === null ? h.data.items : [...lama, ...h.data.items]));
      setBerikut(h.data.hasMore ? h.data.nextCursor : null);
    },
    [api],
  );

  useEffect(() => {
    setItem(null);
    void muat(saringan);
  }, [muat, saringan]);

  useEffect(() => {
    void api.angka().then((h) => {
      if (h.ok) setAngka(h.data);
    });
  }, [api]);

  if (galat?.status === 403 && galat.kode !== RC.csrfDitolak) return <LayarTanpaAksesHakSubjek />;

  const tampilkan = (s: KelompokStatus, t: Tanda | "") => {
    setStatus(s);
    setTanda(t);
  };

  const cari = (e: SyntheticEvent) => {
    e.preventDefault();
    const v = nomor.trim();
    if (v !== "" && !nomorSah(v)) {
      setGalatNomor("Nomor permintaan berformat DS-YYMMDD-XXXXXX, misalnya DS-270301-B7R1KC.");
      return;
    }
    setGalatNomor(null);
    setNomorAktif(v.toUpperCase());
  };

  const nilai = (n: number | undefined) => (n === undefined ? "–" : n.toLocaleString("id-ID"));

  return (
    <Halaman
      judul="Permintaan hak subjek data"
      bantu={
        <>
          Batas penanganan 3 x 24 jam sejak pasien mengajukan. Permintaan dengan sisa waktu 12 jam atau kurang ditandai Mendesak. Keterangan pemohon hanya
          terlihat di halaman permintaan. Semua waktu dalam WIB.
        </>
      }
    >
      <div className="bo-ringkas bo-ringkas--4" aria-label="Ringkasan antrean">
        <StatTile
          label="Diterima"
          icon="inbox"
          value={nilai(angka?.received)}
          detail="Belum mulai diproses"
          footer={
            <Button
              variant="text"
              onClick={() => {
                tampilkan("received", "");
              }}
            >
              Tampilkan
            </Button>
          }
        />
        <StatTile
          label="Diproses"
          icon="description"
          value={nilai(angka?.in_progress)}
          detail="Menunggu keputusan"
          footer={
            <Button
              variant="text"
              onClick={() => {
                tampilkan("in_progress", "");
              }}
            >
              Tampilkan
            </Button>
          }
        />
        <StatTile
          label="Mendesak"
          icon="schedule"
          value={nilai(angka?.urgent)}
          detail="Sisa 12 jam atau kurang"
          footer={
            <Button
              variant="text"
              onClick={() => {
                tampilkan("open", "urgent");
              }}
            >
              Tampilkan
            </Button>
          }
        />
        <StatTile
          label="Lewat batas"
          icon="warning"
          value={nilai(angka?.overdue)}
          detail="Melewati 3 x 24 jam"
          footer={
            <Button
              variant="text"
              onClick={() => {
                tampilkan("open", "overdue");
              }}
            >
              Tampilkan
            </Button>
          }
        />
      </div>

      <div className="bo-filter-baris">
        <div className="rs-field bo-filter">
          <label className="rs-field__label" htmlFor={idStatus}>
            Status
          </label>
          <select
            id={idStatus}
            className="rs-field__input"
            value={status}
            onChange={(e) => {
              setStatus(e.target.value as KelompokStatus);
            }}
          >
            {PILIHAN_STATUS.map((p) => (
              <option key={p.nilai} value={p.nilai}>
                {p.label}
              </option>
            ))}
          </select>
        </div>
        <div className="rs-field bo-filter">
          <label className="rs-field__label" htmlFor={idTanda}>
            Batas waktu
          </label>
          <select
            id={idTanda}
            className="rs-field__input"
            value={terbuka(status) ? tanda : ""}
            disabled={!terbuka(status)}
            onChange={(e) => {
              setTanda(e.target.value as Tanda | "");
            }}
          >
            <option value="">Semua</option>
            {PILIHAN_TANDA.map((p) => (
              <option key={p.nilai} value={p.nilai}>
                {p.label}
              </option>
            ))}
          </select>
        </div>
        <div className="rs-field bo-filter">
          <label className="rs-field__label" htmlFor={idJenis}>
            Jenis
          </label>
          <select
            id={idJenis}
            className="rs-field__input"
            value={jenis}
            onChange={(e) => {
              setJenis(e.target.value as JenisPermintaan | "");
            }}
          >
            <option value="">Semua jenis</option>
            {URUTAN_JENIS.map((j) => (
              <option key={j} value={j}>
                {LABEL_JENIS[j]}
              </option>
            ))}
          </select>
        </div>
        <form className="rs-field bo-filter" onSubmit={cari} role="search" aria-label="Cari nomor permintaan">
          <label className="rs-field__label" htmlFor={idNomor}>
            Nomor permintaan
          </label>
          <span className="bo-aksi">
            <input
              id={idNomor}
              className="rs-field__input"
              value={nomor}
              placeholder="DS-270301-B7R1KC"
              autoComplete="off"
              aria-invalid={galatNomor === null ? undefined : true}
              onChange={(e) => {
                setNomor(e.target.value);
              }}
            />
            <Button type="submit" variant="secondary">
              Cari
            </Button>
          </span>
          {galatNomor === null ? null : (
            <p role="alert" className="rs-field__error">
              <span aria-hidden="true" className="rs-field__error-icon">
                !
              </span>
              <span>{galatNomor}</span>
            </p>
          )}
        </form>
      </div>

      {galat === null ? null : (
        <Alert variant="danger" title="Antrean gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {item === null && galat === null ? (
        <Card loading aria-label="Memuat antrean" />
      ) : item !== null && item.length === 0 ? (
        <Card>
          <h2>Tidak ada permintaan</h2>
          <p>Tidak ada permintaan pada saringan ini.</p>
        </Card>
      ) : item === null ? null : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel rs-tabel-ringkas">
            <caption className="bo-sr">Antrean permintaan hak subjek data</caption>
            <thead>
              <tr>
                <th scope="col">Nomor</th>
                <th scope="col" className="rs-kol-lebar">
                  Jenis
                </th>
                <th scope="col">Status</th>
                <th scope="col" className="rs-kol-lebar">
                  Sisa waktu
                </th>
                <th scope="col" className="rs-kol-lebar">
                  Batas waktu (WIB)
                </th>
                <th scope="col" className="rs-kol-lebar">
                  Diajukan (WIB)
                </th>
                <th scope="col">Aksi</th>
              </tr>
            </thead>
            <tbody>
              {item.map((r) => {
                const sisa =
                  r.urgency === "closed" ? (
                    <span className="bo-kecil">Diputuskan {formatWib(r.status_changed_at)}</span>
                  ) : (
                    <span className="bo-aksi">
                      <span>{formatSisa(r.seconds_remaining)}</span>
                      {r.urgency === "on_track" ? null : <Badge tone={NADA_TANDA[r.urgency]}>{LABEL_TANDA[r.urgency]}</Badge>}
                    </span>
                  );
                return (
                  <tr key={r.request_id}>
                    <th scope="row" className="rs-sel-utama">
                      <span>{r.request_number}</span>
                      <RingkasPonsel
                        butir={[
                          // Sisa waktu (dan tanda mendekati/lewat batas) paling atas: penentu urutan kerja DPO.
                          { label: "Sisa waktu", nilai: sisa, penuh: true },
                          { label: "Jenis", nilai: LABEL_JENIS[r.request_type], penuh: true },
                          { label: "Batas waktu", nilai: formatWib(r.due_at), penuh: true },
                          { label: "Diajukan", nilai: formatWib(r.created_at), penuh: true },
                        ]}
                      />
                    </th>
                    <td className="rs-kol-lebar">{LABEL_JENIS[r.request_type]}</td>
                    <td>
                      <Badge tone={NADA_STATUS[r.status]}>{LABEL_STATUS[r.status]}</Badge>
                    </td>
                    <td className="rs-kol-lebar">{sisa}</td>
                    <td className="rs-kol-lebar">{formatWib(r.due_at)}</td>
                    <td className="rs-kol-lebar">{formatWib(r.created_at)}</td>
                    <td>
                      <Link href={`/hak-subjek/${r.request_id}`} prefetch={false} className="rs-btn rs-btn--secondary">
                        Buka
                        <span className="bo-sr"> permintaan {r.request_number}</span>
                      </Link>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          {berikut === null ? null : (
            <Button variant="secondary" onClick={() => void muat(saringan, berikut)}>
              Muat lebih banyak
            </Button>
          )}
        </div>
      )}
    </Halaman>
  );
}
