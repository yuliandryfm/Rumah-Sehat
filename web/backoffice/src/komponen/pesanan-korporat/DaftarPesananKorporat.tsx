"use client";

import { Alert, Badge, Button, Card, RingkasPonsel } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { buatKlienPesananKorporat, type Gagal, type KlienPesananKorporat, type PesananKorporat } from "../../lib/pesanan-korporat/klien.ts";
import {
  PANJANG_CARI_NOMOR_MAKS,
  STATUS_PESANAN,
  cariNomorSah,
  formatJadwal,
  keteranganIntegrasi,
  labelStatusPesanan,
  penandaPenerusan,
  penandaTindakLanjut,
  rutePesanan,
  type StatusPesanan,
} from "../../lib/pesanan-korporat/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { Halaman } from "../Halaman.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DaftarPesananKorporatProps {
  readonly csrfToken: string;
  /** Jeda sebelum pencarian nomor dikirim saat mengetik (ms). Enter mengirim seketika. */
  readonly jedaCari?: number;
  /** Saringan awal dari `?status` (mis. `paid_awaiting_schedule` = antrean penjadwalan); kosong = semua status. */
  readonly status?: StatusPesanan;
  /** Hanya untuk test. */
  readonly klien?: KlienPesananKorporat;
}

/** Jeda bawaan pencarian nomor sambil mengetik (sama dengan daftar pesanan HR). */
const JEDA_CARI_BAWAAN = 400;

/**
 * Pesanan korporat semua perusahaan untuk Layanan Pelanggan (US-1911 AC1, layar penjadwalan TD-738), terbaru dulu.
 * Nomor pesanan `PK-YYMMDD-XXXXXX` tampil di bawah nama perusahaan dan dapat dicari penuh atau sebagian di server
 * (TD-850; aturan sama dengan pencarian HR, TD-910), digabung dengan saringan status.
 * Kolom "Penerusan ke klinik" menandai pesanan yang klinik pelaksananya tidak berintegrasi Aktif: pesanan itu tidak
 * diteruskan otomatis ke sistem klinik (TD-740(f)), dan pesanan yang pesannya tidak diterima klinik sebagai "Perlu tindak
 * lanjut" (US-1917 AC2, TD-740(a)). Tanpa harga, invoice, dan data peserta. Otorisasi di API Rust.
 */
export function DaftarPesananKorporat({ csrfToken, jedaCari = JEDA_CARI_BAWAAN, status: awal, klien }: DaftarPesananKorporatProps) {
  const api = useMemo(() => klien ?? buatKlienPesananKorporat(csrfToken), [klien, csrfToken]);
  const [status, setStatus] = useState<StatusPesanan | "">(awal ?? "");
  const [item, setItem] = useState<readonly PesananKorporat[] | null>(null);
  const [berikut, setBerikut] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const idStatus = useId();
  const idCari = useId();
  const idPetunjuk = useId();
  const [teks, setTeks] = useState("");
  /** Nomor yang sedang dicari (sudah dikirim); kosong = tanpa pencarian. */
  const [cari, setCari] = useState("");
  const teksSah = cariNomorSah(teks);
  /** Jawaban terlambat (saringan sudah berganti) dibuang, bukan menimpa daftar. */
  const urutan = useRef(0);

  const muat = useCallback(
    async (filter: StatusPesanan | "", nomorCari: string, cursor?: string) => {
      const nomor = cursor === undefined ? ++urutan.current : urutan.current;
      const h = await api.daftar(filter === "" ? undefined : filter, cursor, nomorCari === "" ? undefined : nomorCari);
      if (nomor !== urutan.current) return;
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
    void muat(status, cari);
  }, [muat, status, cari]);

  useEffect(() => {
    const t = teks.trim();
    // Teks yang pasti bukan nomor pesanan tidak dikirim; petunjuk di bawah kotak menjelaskannya.
    if (t === cari || !cariNomorSah(t)) return undefined;
    const pewaktu = setTimeout(() => {
      setCari(t);
    }, jedaCari);
    return () => {
      clearTimeout(pewaktu);
    };
  }, [teks, cari, jedaCari]);

  const tanpaIntegrasi = item?.filter((i) => !i.partner_integration.forwarded_automatically).length ?? 0;
  const perluTindakLanjut = item?.filter((i) => penandaTindakLanjut(i.forwarding_issue) !== null).length ?? 0;

  return (
    <Halaman
      judul="Pesanan korporat"
      bantu={
        <>
          Pesanan semua perusahaan, terbaru di atas. Pesanan berstatus Lunas, menunggu jadwal dijadwalkan dari halaman pesanan. Pesanan ke klinik yang
          integrasinya tidak Aktif atau belum dikonfigurasi tidak diteruskan otomatis ke sistem klinik. Waktu dibuat dalam WIB; jadwal dalam zona waktu lokasi.
        </>
      }
    >
      <form
        className="bo-filter-baris"
        role="search"
        aria-label="Cari dan saring pesanan"
        onSubmit={(e) => {
          e.preventDefault();
          const t = teks.trim();
          if (cariNomorSah(t)) setCari(t);
        }}
      >
        <div className="rs-field bo-filter bo-filter--lebar">
          <label className="rs-field__label" htmlFor={idCari}>
            Nomor pesanan
          </label>
          <input
            id={idCari}
            type="search"
            className="rs-field__input"
            placeholder="Mis. PK-261220-7K3QXP atau 7K3QXP"
            autoComplete="off"
            spellCheck={false}
            maxLength={PANJANG_CARI_NOMOR_MAKS}
            value={teks}
            aria-invalid={teksSah ? undefined : true}
            aria-describedby={teksSah ? undefined : idPetunjuk}
            onChange={(e) => {
              setTeks(e.target.value);
            }}
          />
          {teksSah ? null : (
            <p id={idPetunjuk} className="bo-sub" role="status">
              Nomor pesanan hanya berisi huruf, angka, dan tanda hubung.
            </p>
          )}
        </div>
        <div className="rs-field bo-filter">
          <label className="rs-field__label" htmlFor={idStatus}>
            Status
          </label>
          <select
            id={idStatus}
            className="rs-field__input"
            value={status}
            onChange={(e) => {
              setStatus(e.target.value as StatusPesanan | "");
            }}
          >
            <option value="">Semua status</option>
            {STATUS_PESANAN.map((s) => (
              <option key={s} value={s}>
                {labelStatusPesanan(s).label}
              </option>
            ))}
          </select>
        </div>
      </form>
      {galat === null ? null : (
        <Alert variant="danger" title="Daftar pesanan gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {perluTindakLanjut > 0 ? (
        <Alert variant="warning" title="Ada pesanan yang perlu tindak lanjut">
          {`${String(perluTindakLanjut)} pesanan di daftar ini belum diterima sistem klinik. Buka pesanannya, hubungi klinik, lalu ubah jadwal atau minta Keuangan mengajukan penutupan manual bila klinik tidak dapat melaksanakan.`}
        </Alert>
      ) : null}
      {tanpaIntegrasi > 0 ? (
        <Alert variant="warning" title="Ada pesanan yang tidak diteruskan otomatis">
          {`${String(tanpaIntegrasi)} pesanan di daftar ini dilaksanakan klinik yang integrasinya tidak Aktif atau belum dikonfigurasi. Pesanan dan jadwalnya tidak diteruskan otomatis ke sistem klinik; hubungi klinik secara manual dan kirimkan daftar peserta.`}
        </Alert>
      ) : null}
      {item === null && galat === null ? (
        <Card loading aria-label="Memuat pesanan" />
      ) : item !== null && item.length === 0 ? (
        <Card>
          <h2>{cari !== "" ? "Tidak ada pesanan dengan nomor itu" : status === "" ? "Belum ada pesanan" : "Tidak ada pesanan dengan status ini"}</h2>
          <p>
            {cari !== ""
              ? "Periksa nomornya atau ketik sebagian saja, misalnya 6 karakter terakhir. Pencarian berlaku bersama saringan status."
              : status === ""
                ? "Pesanan muncul setelah HR perusahaan mengonfirmasi pesanan."
                : "Pilih status lain atau Semua status."}
          </p>
        </Card>
      ) : item === null ? null : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel rs-tabel-ringkas">
            <caption className="bo-sr">Pesanan korporat semua perusahaan</caption>
            <thead>
              <tr>
                <th scope="col">Perusahaan dan paket</th>
                <th scope="col" className="rs-kol-lebar">
                  Klinik pelaksana
                </th>
                <th scope="col" className="rs-kol-lebar">
                  Penerusan ke klinik
                </th>
                <th scope="col" className="bo-kanan rs-kol-lebar">
                  Peserta
                </th>
                <th scope="col" className="rs-kol-lebar">
                  Jadwal
                </th>
                <th scope="col">Status</th>
              </tr>
            </thead>
            <tbody>
              {item.map((i) => {
                const s = labelStatusPesanan(i.status);
                const jadwal =
                  i.schedule_starts_at === null || i.schedule_starts_at === undefined ? "-" : formatJadwal(i.schedule_starts_at, i.schedule_time_zone ?? "");
                return (
                  <tr key={i.corporate_order_id}>
                    <th scope="row" className="rs-sel-utama">
                      <Link href={rutePesanan(i.corporate_order_id)} prefetch={false}>
                        {i.company_legal_name}
                      </Link>
                      {i.order_number === null || i.order_number === undefined ? null : <span className="bo-sub bo-nomor-pesanan">{i.order_number}</span>}
                      <span className="bo-sub">
                        {i.service_name} · dibuat {formatWib(i.created_at)}
                      </span>
                      <RingkasPonsel
                        butir={[
                          { label: "Klinik", nilai: i.partner_name, penuh: true },
                          { label: "Penerusan", nilai: <Penerusan pesanan={i} />, penuh: true },
                          { label: "Peserta", nilai: <span className="bo-angka">{i.participant_count}</span> },
                          { label: "Jadwal", nilai: jadwal },
                        ]}
                      />
                    </th>
                    <td className="rs-kol-lebar">{i.partner_name}</td>
                    <td className="rs-kol-lebar">
                      <Penerusan pesanan={i} />
                    </td>
                    <td className="bo-kanan bo-angka rs-kol-lebar">{i.participant_count}</td>
                    <td className="rs-kol-lebar">{jadwal}</td>
                    <td className="rs-sel-status">
                      <Badge tone={s.tone}>{s.label}</Badge>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          {berikut === null ? null : (
            <Button variant="secondary" onClick={() => void muat(status, cari, berikut)}>
              Muat lebih banyak
            </Button>
          )}
        </div>
      )}
    </Halaman>
  );
}

/**
 * Penanda penerusan ke klinik satu pesanan: "Perlu tindak lanjut" (pesan tidak diterima klinik) mendahului penanda
 * integrasi. Dipakai di kolom desktop dan di ringkasan ponsel (TD-1540); hanya satu yang terlihat per ukuran layar.
 */
function Penerusan({ pesanan: i }: { readonly pesanan: PesananKorporat }) {
  const t = penandaTindakLanjut(i.forwarding_issue);
  if (t !== null) {
    return (
      <>
        <Badge tone="danger">{t.label}</Badge>
        <span className="bo-sub">{t.keterangan}</span>
      </>
    );
  }
  const p = penandaPenerusan(i.partner_integration.forwarded_automatically);
  return (
    <>
      <Badge tone={p.tone}>{p.label}</Badge>
      <span className="bo-sub">{keteranganIntegrasi(i.partner_integration)}</span>
    </>
  );
}
