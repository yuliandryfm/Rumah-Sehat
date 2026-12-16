"use client";

import { Alert, Badge, Button, Card, Icon, TextField } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { buatKlienPesananKorporat, type DetailPesananKorporat as Detail, type Gagal, type KlienPesananKorporat } from "../../lib/pesanan-korporat/klien.ts";
import {
  formatJadwal,
  labelLokasi,
  labelStatusIntegrasi,
  labelStatusPesanan,
  labelZona,
  penandaPenerusan,
  susunWaktuMulai,
  teksTanpaIntegrasi,
  zonaDikenal,
} from "../../lib/pesanan-korporat/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { KonfirmasiAksi } from "../pemulihan/KonfirmasiAksi.tsx";
import { KehadiranPesananKorporat } from "./KehadiranPesananKorporat.tsx";
import { Halaman } from "../Halaman.tsx";

export interface DetailPesananKorporatProps {
  readonly csrfToken: string;
  readonly pesananId: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPesananKorporat;
}

/**
 * Detail pesanan korporat dan penetapan jadwal untuk Layanan Pelanggan (US-1911 AC1, AC2; TD-738). Jadwal diisi dalam
 * zona waktu klinik pelaksana (AB-40) dan hanya untuk pesanan Lunas, menunggu jadwal; satu jadwal per pesanan, tidak
 * dapat diubah sesudah disimpan (PT-63). Klinik yang integrasinya tidak Aktif diberi pemberitahuan: pesanan dan jadwal
 * tidak diteruskan otomatis ke sistem klinik (TD-740(f)). Pesanan Terjadwal atau Selesai menampilkan pencatatan kehadiran
 * dari laporan klinik (US-1912, KEPUTUSAN-1788). Otorisasi dan aturan lunas tetap di API Rust.
 */
export function DetailPesananKorporat({ csrfToken, pesananId, klien }: DetailPesananKorporatProps) {
  const api = useMemo(() => klien ?? buatKlienPesananKorporat(csrfToken), [klien, csrfToken]);
  const [d, setD] = useState<Detail | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [tanggal, setTanggal] = useState("");
  const [jam, setJam] = useState("");
  const [galatIsian, setGalatIsian] = useState<string | null>(null);
  const [konfirmasi, setKonfirmasi] = useState<string | null>(null);
  const [galatAksi, setGalatAksi] = useState<Gagal | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const pemicu = useRef<HTMLButtonElement | null>(null);

  const muat = useCallback(async () => {
    const h = await api.detail(pesananId);
    if (h.ok) {
      setD(h.data);
      setGalat(null);
    } else setGalat(h);
  }, [api, pesananId]);

  useEffect(() => {
    void muat();
  }, [muat]);

  if (galat !== null) {
    return galat.status === 404 ? (
      <Halaman judul="Pesanan tidak ditemukan">
        <p>Pesanan ini tidak ada atau tidak tersedia untuk akun Anda.</p>
        <Link className="rs-btn rs-btn--primary" href="/pesanan-korporat" prefetch={false}>
          Kembali ke daftar pesanan
        </Link>
      </Halaman>
    ) : (
      <Alert variant="danger" title="Pesanan gagal dimuat">
        {galat.pesan}
      </Alert>
    );
  }
  if (d === null) return <Card loading aria-label="Memuat pesanan" />;

  const o = d.order;
  const status = labelStatusPesanan(o.status);
  const penerusan = penandaPenerusan(o.partner_integration.forwarded_automatically);
  const zona = d.partner_time_zone;
  const dapatDijadwalkan = o.status === "paid_awaiting_schedule";

  const periksa = (tombol: HTMLButtonElement): void => {
    setGalatAksi(null);
    setInfo(null);
    const mulai = susunWaktuMulai(tanggal, jam, zona);
    if (mulai === null) {
      setGalatIsian("Isi tanggal dan jam mulai pelaksanaan.");
      return;
    }
    if (new Date(mulai).getTime() <= Date.now()) {
      setGalatIsian("Waktu mulai harus setelah saat ini.");
      return;
    }
    setGalatIsian(null);
    pemicu.current = tombol;
    setKonfirmasi(mulai);
  };

  const tutup = (): void => {
    setKonfirmasi(null);
    pemicu.current?.focus();
  };

  const simpan = async (): Promise<void> => {
    if (konfirmasi === null || sibuk) return;
    setSibuk(true);
    const h = await api.jadwalkan(o.corporate_order_id, konfirmasi);
    setSibuk(false);
    setKonfirmasi(null);
    if (!h.ok) {
      const pesanIsian = h.isian["starts_at"];
      if (pesanIsian === undefined) setGalatAksi(h);
      else setGalatIsian(pesanIsian);
      return;
    }
    setInfo(`Jadwal tersimpan: ${formatJadwal(h.data.schedule.starts_at, h.data.schedule.time_zone)}. Pesanan kini Terjadwal.`);
    await muat();
  };

  return (
    <Halaman
      judul={o.company_legal_name}
      remah={
        <>
          <Link href="/pesanan-korporat" prefetch={false}>
            Pesanan korporat
          </Link>
          <Icon name="chevron_right" size={16} />
          <span>{o.service_name}</span>
        </>
      }
      bantu={
        <>
          {o.service_name} · {o.partner_name} · dibuat {formatWib(o.created_at)}
        </>
      }
      sub={
        <div className="bo-penanda">
          <Badge tone={status.tone}>{status.label}</Badge>
          <Badge tone={penerusan.tone}>{penerusan.label}</Badge>
        </div>
      }
    >
      {o.partner_integration.forwarded_automatically ? null : (
        <Alert variant="warning" title="Klinik belum terintegrasi">
          {teksTanpaIntegrasi(o.partner_name, o.partner_integration)}
        </Alert>
      )}
      {info === null ? null : (
        <Alert variant="success" title="Pesanan terjadwal">
          {info}
        </Alert>
      )}
      <div className="bo-dua">
        <div className="bo-panel">
          <h2>Jadwal pelaksanaan</h2>
          {d.schedule !== null && d.schedule !== undefined ? (
            <dl className="bo-dl">
              <dt>Waktu mulai</dt>
              <dd>{formatJadwal(d.schedule.starts_at, d.schedule.time_zone)}</dd>
              <dt>Lokasi</dt>
              <dd>{d.schedule.location_address}</dd>
              <dt>Ditetapkan</dt>
              <dd>{formatWib(d.schedule.scheduled_at)}</dd>
            </dl>
          ) : dapatDijadwalkan ? (
            zonaDikenal(zona) ? (
              <>
                <p className="bo-sub">
                  Catat jadwal yang sudah dikonfirmasi klinik. Jam diisi dalam zona waktu klinik ({labelZona(zona)}). Jadwal tidak dapat diubah setelah disimpan.
                </p>
                <div className="bo-dua">
                  <TextField
                    label="Tanggal pelaksanaan"
                    type="date"
                    value={tanggal}
                    invalid={galatIsian !== null}
                    onChange={(e) => {
                      setTanggal(e.target.value);
                      setGalatIsian(null);
                    }}
                  />
                  <TextField
                    label={`Jam mulai (${labelZona(zona)})`}
                    type="time"
                    value={jam}
                    {...(galatIsian === null ? {} : { error: galatIsian })}
                    onChange={(e) => {
                      setJam(e.target.value);
                      setGalatIsian(null);
                    }}
                  />
                </div>
                {konfirmasi === null ? (
                  <div className="bo-aksi">
                    <Button
                      onClick={(e) => {
                        periksa(e.currentTarget);
                      }}
                    >
                      Tetapkan jadwal
                    </Button>
                  </div>
                ) : (
                  <KonfirmasiAksi
                    judul="Tetapkan jadwal ini?"
                    labelAksi="Simpan jadwal"
                    varian="primary"
                    sibuk={sibuk}
                    onBatal={tutup}
                    onKirim={() => void simpan()}
                  >
                    <p>
                      {formatJadwal(konfirmasi, zona)} di {o.location_kind === "onsite" ? (o.onsite_address ?? "-") : o.partner_name}. HR dan peserta tertaut
                      melihat jadwal ini. Jadwal tidak dapat diubah setelah disimpan.
                      {o.partner_integration.forwarded_automatically ? null : " Jadwal ini tidak diteruskan otomatis ke sistem klinik; hubungi klinik secara manual."}
                    </p>
                  </KonfirmasiAksi>
                )}
                {galatAksi === null ? null : (
                  <Alert variant="danger" title="Jadwal tidak tersimpan">
                    {galatAksi.pesan}
                  </Alert>
                )}
              </>
            ) : (
              <Alert variant="warning" title="Zona waktu klinik tidak dikenal">
                {`Zona waktu klinik (${zona}) bukan WIB, WITA, atau WIT, jadi jadwal belum dapat diisi dari halaman ini.`}
              </Alert>
            )
          ) : (
            <p className="bo-sub">
              {o.status === "awaiting_payment"
                ? "Pesanan belum lunas. Jadwal dapat ditetapkan setelah invoice lunas."
                : "Pesanan ini tidak dijadwalkan (status bukan Lunas, menunggu jadwal)."}
            </p>
          )}
        </div>
        <div className="bo-panel">
          <h2>Pesanan</h2>
          <dl className="bo-dl">
            <dt>Paket</dt>
            <dd>{o.service_name}</dd>
            <dt>Klinik pelaksana</dt>
            <dd>{o.partner_name}</dd>
            <dt>Integrasi klinik</dt>
            <dd>
              {labelStatusIntegrasi(o.partner_integration.status)}
              {o.partner_integration.status === "active" && !o.partner_integration.outbound_configured ? (
                <span className="bo-sub">Belum dikonfigurasi</span>
              ) : null}
            </dd>
            <dt>Lokasi</dt>
            <dd>
              {labelLokasi(o.location_kind)}
              {o.location_kind === "onsite" && o.onsite_address !== null && o.onsite_address !== undefined ? (
                <span className="bo-sub">{o.onsite_address}</span>
              ) : null}
            </dd>
            <dt>Peserta</dt>
            <dd>{`${String(o.participant_count)} orang`}</dd>
          </dl>
          <h3>Riwayat status</h3>
          <ol className="bo-riwayat" aria-label="Riwayat status pesanan">
            {d.status_history.map((h, n) => (
              <li key={`${h.status}-${String(n)}`}>
                <div>
                  {labelStatusPesanan(h.status).label}
                  <span className="bo-sub">{formatWib(h.changed_at)}</span>
                </div>
              </li>
            ))}
          </ol>
        </div>
      </div>
      {o.status === "scheduled" || o.status === "completed" ? <KehadiranPesananKorporat klien={api} pesananId={o.corporate_order_id} /> : null}
    </Halaman>
  );
}
