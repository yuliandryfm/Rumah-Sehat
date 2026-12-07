"use client";

import { Alert, Button, Checkbox, Dialog, Icon, Skeleton } from "@rs/ui";
import Link from "next/link";
import { useEffect, useId, useRef, useState } from "react";
import {
  ANGGOTA_MAKS_PER_KIRIMAN,
  PESAN_PESERTA_TIDAK_ADA,
  type Gagal,
  type GagalGrup,
  type HasilUbahAnggota,
  type KlienGrup,
} from "../../lib/grup/klien.ts";
import type { KlienPeserta, RingkasanPeserta } from "../../lib/peserta/klien.ts";
import { PANJANG_CARI_MAKS, RUTE_TAMBAH_PESERTA } from "../../lib/peserta/model.ts";

export interface DialogTambahAnggotaProps {
  readonly buka: boolean;
  readonly grupId: string;
  readonly grupNama: string;
  readonly klienPeserta: KlienPeserta;
  readonly klienGrup: KlienGrup;
  readonly tutup: () => void;
  readonly berhasil: (hasil: HasilUbahAnggota) => void;
  /** Galat akses atau 404 (grup/peserta hilang) diteruskan ke halaman. */
  readonly galatLain: (g: GagalGrup) => void;
}

const JEDA_CARI = 300;

/**
 * Dialog tambah anggota (CR-051 P3, US-1919 AC5): cari dan pilih banyak peserta perusahaan. "Sudah di grup ini"
 * diturunkan dari `groups` tiap peserta di daftar peserta (tanpa penanda baru dari server) dan tidak dapat dipilih.
 * Pilihan bertahan antar pencarian dan halaman; satu kiriman paling banyak 500 peserta (batas server).
 * Hanya berisi data tersamar yang sama dengan daftar peserta; tidak ada penyimpanan di peramban.
 */
export function DialogTambahAnggota({ buka, grupId, grupNama, klienPeserta, klienGrup, tutup, berhasil, galatLain }: DialogTambahAnggotaProps) {
  const [teks, setTeks] = useState("");
  const [cari, setCari] = useState("");
  const [butir, setButir] = useState<readonly RingkasanPeserta[] | null>(null);
  const [lanjut, setLanjut] = useState<string | null>(null);
  const [galatMuat, setGalatMuat] = useState<Gagal | null>(null);
  const [terpilih, setTerpilih] = useState<readonly string[]>([]);
  const [sibuk, setSibuk] = useState(false);
  const [memuat, setMemuat] = useState(false);
  const [galatKirim, setGalatKirim] = useState<GagalGrup | null>(null);
  const [versi, setVersi] = useState(0);
  const urutan = useRef(0);
  const idCari = useId();
  const isianCari = useRef<HTMLElement | null>(null);

  useEffect(() => {
    if (!buka) return;
    setTeks("");
    setCari("");
    setTerpilih([]);
    setGalatKirim(null);
    setSibuk(false);
  }, [buka]);

  useEffect(() => {
    if (!buka) return;
    const nomor = ++urutan.current;
    setButir(null);
    setGalatMuat(null);
    void (async () => {
      const h = await klienPeserta.daftar({ ...(cari === "" ? {} : { q: cari }), limit: 50 });
      if (nomor !== urutan.current) return;
      if (h.ok) {
        setButir(h.data.items);
        setLanjut(h.data.hasMore ? h.data.nextCursor : null);
      } else {
        setGalatMuat(h);
      }
    })();
  }, [buka, cari, klienPeserta, versi]);

  useEffect(() => {
    const t = teks.trim();
    if (t === cari) return undefined;
    const pewaktu = setTimeout(() => {
      setCari(t);
    }, JEDA_CARI);
    return () => {
      clearTimeout(pewaktu);
    };
  }, [teks, cari]);

  const muatLagi = async () => {
    if (lanjut === null || memuat) return;
    const nomor = urutan.current;
    setMemuat(true);
    const h = await klienPeserta.daftar({ ...(cari === "" ? {} : { q: cari }), limit: 50, cursor: lanjut });
    setMemuat(false);
    if (nomor !== urutan.current) return;
    if (h.ok) {
      setButir((lama) => [...(lama ?? []), ...h.data.items]);
      setLanjut(h.data.hasMore ? h.data.nextCursor : null);
    } else setGalatMuat(h);
  };

  const sudahAnggota = (p: RingkasanPeserta) => p.groups.some((g) => g.corporate_participant_group_id === grupId);
  const semuaSudah = butir !== null && cari === "" && lanjut === null && butir.every(sudahAnggota);
  const penuh = terpilih.length >= ANGGOTA_MAKS_PER_KIRIMAN;

  const kirim = async () => {
    if (sibuk || terpilih.length === 0) return;
    setSibuk(true);
    setGalatKirim(null);
    const h = await klienGrup.tambahAnggota(grupId, terpilih);
    setSibuk(false);
    if (h.ok) {
      berhasil(h.data);
      return;
    }
    if (h.status === 401 || h.status === 403) galatLain(h);
    else if (h.status === 404) {
      // Satu peserta terpilih sudah dihapus: grup tetap ada, jadi galat tampil di dalam dialog dan kandidat dimuat ulang.
      setGalatKirim({ ...h, pesan: PESAN_PESERTA_TIDAK_ADA });
      setTerpilih([]);
      setVersi((v) => v + 1);
    } else setGalatKirim(h);
  };

  return (
    <Dialog
      open={buka}
      title={`Tambah anggota ke ${grupNama}`}
      description="Pilih karyawan dari daftar peserta perusahaan Anda. Karyawan boleh masuk beberapa grup; yang sudah di grup ini tidak dapat dipilih lagi."
      dismissible={!sibuk}
      onClose={tutup}
      initialFocusRef={isianCari}
      className="kp-dialog-lebar"
      actions={
        <>
          <span className="kp-kecil kp-tanpa-nilai kp-grow" role="status">
            {terpilih.length} peserta dipilih · paling banyak {ANGGOTA_MAKS_PER_KIRIMAN} sekali tambah
          </span>
          <Button variant="secondary" onClick={tutup} disabled={sibuk}>
            Batal
          </Button>
          <Button onClick={() => void kirim()} disabled={terpilih.length === 0} loading={sibuk} loadingLabel="Menambahkan...">
            {terpilih.length === 0 ? "Tambahkan peserta" : `Tambahkan ${String(terpilih.length)} peserta`}
          </Button>
        </>
      }
    >
      <div className="kp-cari kp-cari--penuh">
        <Icon name="search" className="kp-cari__ikon" />
        <label htmlFor={idCari} className="rs-sr-only">
          Cari peserta
        </label>
        <input
          id={idCari}
          ref={(el) => {
            isianCari.current = el;
          }}
          type="search"
          className="rs-field__input kp-cari__isian"
          placeholder="Cari nama, email, nomor HP, atau nomor induk karyawan"
          autoComplete="off"
          maxLength={PANJANG_CARI_MAKS}
          value={teks}
          onChange={(e) => {
            setTeks(e.target.value);
          }}
        />
      </div>
      {galatKirim === null ? null : (
        <Alert variant="danger" title="Anggota belum ditambahkan">
          {galatKirim.pesan}
        </Alert>
      )}
      {galatMuat === null ? null : (
        <Alert variant="danger" title="Daftar peserta tidak dapat dimuat">
          {galatMuat.pesan}
        </Alert>
      )}
      {butir === null && galatMuat === null ? <Skeleton lines={4} /> : null}
      {butir !== null && butir.length === 0 && cari !== "" ? <p className="kp-tanpa-nilai">Tidak ada peserta yang cocok.</p> : null}
      {semuaSudah ? (
        <div className="kp-kosong-inline">
          <p>{butir.length === 0 ? "Belum ada peserta di perusahaan Anda." : "Semua peserta perusahaan sudah ada di grup ini."}</p>
          <Link href={RUTE_TAMBAH_PESERTA} prefetch={false}>
            Tambah peserta baru
          </Link>
        </div>
      ) : null}
      {butir !== null && butir.length > 0 && !semuaSudah ? (
        <fieldset className="kp-pilih-anggota">
          <legend className="rs-sr-only">Peserta perusahaan</legend>
          {butir.map((p) => {
            const id = p.corporate_participant_id;
            const sudah = sudahAnggota(p);
            const centang = sudah || terpilih.includes(id);
            return (
              <div key={id} className="kp-pilih-anggota__baris">
                <Checkbox
                  label={`${p.full_name}${p.email_masked === null || p.email_masked === undefined ? "" : ` · ${p.email_masked}`}`}
                  checked={centang}
                  disabled={sudah || (penuh && !centang)}
                  onChange={(e) => {
                    setTerpilih((s) => (e.target.checked ? [...s, id] : s.filter((x) => x !== id)));
                  }}
                />
                {sudah ? <span className="kp-chip">Sudah di grup ini</span> : null}
              </div>
            );
          })}
        </fieldset>
      ) : null}
      {lanjut === null ? null : (
        <div>
          <Button variant="secondary" onClick={() => void muatLagi()} loading={memuat} loadingLabel="Memuat...">
            Muat lebih banyak
          </Button>
        </div>
      )}
    </Dialog>
  );
}
