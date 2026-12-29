"use client";

import { Alert, Badge, Button, Card, RingkasPonsel } from "@rs/ui";
import { useCallback, useEffect, useMemo, useState } from "react";
import { buatKlienTindakLanjut, type Gagal, type KewajibanRekanan, type KlienTindakLanjut } from "../../lib/tindak-lanjut-refund/klien.ts";
import {
  SARINGAN_KEWAJIBAN,
  formatRupiah,
  labelJenisPesanan,
  labelKelompok,
  labelStatusKewajiban,
  labelStatusRefund,
  type SaringanKewajiban,
} from "../../lib/tindak-lanjut-refund/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { Halaman } from "../Halaman.tsx";
import { DialogTandaiLunas } from "./DialogTindakLanjut.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DaftarKewajibanRekananProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienTindakLanjut;
}

/**
 * Kewajiban pengembalian rekanan atas refund pasien (TD-2060 di atas TD-1942; US-808 AC3, AC5; AB-34, AB-35): daftar
 * Terbuka dan Selesai, paling lama di atas; Keuangan menandai kewajiban Terbuka lunas dengan rujukan bukti
 * pelunasan. Otorisasi di API Rust; halaman server hanya menampilkan layar ini untuk sub-peran Keuangan.
 */
export function DaftarKewajibanRekanan({ csrfToken, klien }: DaftarKewajibanRekananProps) {
  const api = useMemo(() => klien ?? buatKlienTindakLanjut(csrfToken), [klien, csrfToken]);
  const [saringan, setSaringan] = useState<SaringanKewajiban>("open");
  const [item, setItem] = useState<readonly KewajibanRekanan[] | null>(null);
  const [berikutnya, setBerikutnya] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [memuatLagi, setMemuatLagi] = useState(false);
  const [aktif, setAktif] = useState<KewajibanRekanan | null>(null);
  const [info, setInfo] = useState<string | null>(null);

  const muat = useCallback(
    async (s: SaringanKewajiban, diam = false) => {
      if (!diam) setItem(null);
      setGalat(null);
      const h = await api.daftarKewajiban(s, null);
      if (h.ok) {
        setItem(h.data.item);
        setBerikutnya(h.data.berikutnya);
      } else setGalat(h);
    },
    [api],
  );

  useEffect(() => {
    void muat(saringan);
  }, [muat, saringan]);

  const lanjut = async (): Promise<void> => {
    if (berikutnya === null || memuatLagi) return;
    setMemuatLagi(true);
    const h = await api.daftarKewajiban(saringan, berikutnya);
    setMemuatLagi(false);
    if (!h.ok) {
      setGalat(h);
      return;
    }
    setGalat(null);
    setItem((lama) => [...(lama ?? []), ...h.data.item]);
    setBerikutnya(h.data.berikutnya);
  };

  const terbuka = saringan === "open";

  return (
    <Halaman
      judul="Kewajiban rekanan"
      remah={<span>Keuangan</span>}
      bantu="Dana yang wajib dikembalikan rekanan kepada Ruang Sehat atas refund pasien. Tandai lunas setelah dana dari rekanan diterima, dengan nomor referensi transfernya. Paling lama di atas; waktu dalam WIB."
    >
      {info === null ? null : (
        <Alert variant="success" title="Kewajiban ditandai lunas">
          {info}
        </Alert>
      )}
      <div role="group" aria-label="Saringan status kewajiban" className="bo-aksi bo-tab">
        {SARINGAN_KEWAJIBAN.map((s) => (
          <Button
            key={s.kunci}
            variant={s.kunci === saringan ? "primary" : "secondary"}
            aria-pressed={s.kunci === saringan}
            onClick={() => {
              setInfo(null);
              setSaringan(s.kunci);
            }}
          >
            {s.label}
          </Button>
        ))}
      </div>
      {galat === null ? null : (
        <Alert variant="danger" title="Daftar kewajiban gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {item === null && galat === null ? (
        <Card loading aria-label="Memuat kewajiban rekanan" />
      ) : item !== null && item.length === 0 ? (
        <Card>
          <h2>{terbuka ? "Tidak ada kewajiban terbuka" : "Belum ada kewajiban yang selesai"}</h2>
          <p>
            {terbuka
              ? "Kewajiban rekanan tercatat otomatis saat refund pasien dibuat dan tampil di sini sampai ditandai lunas."
              : "Kewajiban yang sudah ditandai lunas tampil di sini beserta rujukan buktinya."}
          </p>
        </Card>
      ) : item === null ? null : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel rs-tabel-ringkas rs-tabel-ringkas--aksi-bawah">
            <caption className="bo-sr">{terbuka ? "Kewajiban rekanan terbuka, paling lama di atas" : "Kewajiban rekanan selesai, paling lama di atas"}</caption>
            <thead>
              <tr>
                <th scope="col" className="rs-kol-lebar">
                  Dicatat (WIB)
                </th>
                <th scope="col">Rekanan</th>
                <th scope="col" className="rs-kol-lebar">
                  Penyebab
                </th>
                <th scope="col" className="rs-kol-lebar">
                  Status refund pasien
                </th>
                <th scope="col" className="bo-kanan rs-kol-lebar">
                  Nominal
                </th>
                <th scope="col">Status</th>
                <th scope="col">
                  <span className="bo-sr">Aksi</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {item.map((k) => {
                const s = labelStatusKewajiban(k.status);
                const rf = labelStatusRefund(k.refund_status);
                const bisa = k.status === "open";
                const bukti = k.evidence_reference ?? null;
                return (
                  <tr key={k.partner_obligation_id}>
                    <td className="bo-angka rs-kol-lebar">{formatWib(k.created_at)}</td>
                    <th scope="row" className="rs-sel-utama">
                      {k.order.partner_name}
                      <span className="bo-sub">
                        <span className="bo-sel-ref">{k.order.order_number}</span> · {labelJenisPesanan(k.order.order_kind)}
                      </span>
                      <RingkasPonsel
                        butir={[
                          { label: "Nominal", nilai: <strong className="bo-angka">{formatRupiah(k.amount_idr)}</strong> },
                          { label: "Penyebab", nilai: labelKelompok(k.liability_group) },
                          { label: "Refund pasien", nilai: <Badge tone={rf.tone}>{rf.label}</Badge> },
                          { label: "Dicatat", nilai: <span className="bo-angka">{formatWib(k.created_at)}</span> },
                          ...(bukti === null ? [] : [{ label: "Bukti", nilai: <span className="bo-sel-ref">{bukti}</span>, penuh: true }]),
                        ]}
                      />
                    </th>
                    <td className="rs-kol-lebar">{labelKelompok(k.liability_group)}</td>
                    <td className="rs-kol-lebar">
                      <Badge tone={rf.tone}>{rf.label}</Badge>
                    </td>
                    <td className="bo-kanan rs-kol-lebar">
                      <strong className="bo-angka">{formatRupiah(k.amount_idr)}</strong>
                    </td>
                    <td className="rs-sel-status">
                      <Badge tone={s.tone}>{s.label}</Badge>
                      {bisa ? null : <span className="bo-sub">{formatWib(k.status_changed_at)}</span>}
                    </td>
                    <td className={bisa ? "bo-kanan rs-sel-aksi" : "bo-kanan rs-sel-aksi rs-kol-lebar"}>
                      {bisa ? (
                        <Button
                          className="bo-btn-kecil"
                          aria-label={`Tandai lunas kewajiban ${k.order.partner_name} ${k.order.order_number}`}
                          onClick={() => {
                            setInfo(null);
                            setAktif(k);
                          }}
                        >
                          Tandai lunas
                        </Button>
                      ) : bukti === null ? null : (
                        <span className="bo-sub">
                          Bukti <span className="bo-sel-ref">{bukti}</span>
                        </span>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          <div className="bo-kaki-tabel">
            <span>
              {item.length}
              {berikutnya === null ? "" : "+"} kewajiban &middot; nominal dalam rupiah
            </span>
            {berikutnya === null ? null : (
              <Button variant="secondary" onClick={() => void lanjut()} loading={memuatLagi} loadingLabel="Memuat...">
                Muat lebih banyak
              </Button>
            )}
          </div>
        </div>
      )}
      {aktif === null ? null : (
        <DialogTandaiLunas
          kewajiban={aktif}
          klien={api}
          onSelesai={(h) => {
            setInfo(
              h.replayed
                ? `Kewajiban ${aktif.order.partner_name} untuk ${aktif.order.order_number} sudah ditandai lunas sebelumnya dengan rujukan yang sama.`
                : `Kewajiban ${aktif.order.partner_name} untuk ${aktif.order.order_number} Selesai.`,
            );
            setAktif(null);
            void muat(saringan, true);
          }}
          onBerubah={() => void muat(saringan, true)}
          onBatal={() => {
            setAktif(null);
          }}
        />
      )}
    </Halaman>
  );
}
