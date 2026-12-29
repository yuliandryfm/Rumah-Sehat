"use client";

import { Alert, Badge, Button, Card, Icon, TextField } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { buatKlienPesananKorporat, type DetailPesananKorporat as Detail, type Gagal, type KlienPesananKorporat } from "../../lib/pesanan-korporat/klien.ts";
import {
  formatJadwal,
  SEBAB_UBAH_JADWAL,
  labelLokasi,
  labelSebabUbahJadwal,
  labelStatusIntegrasi,
  labelStatusPesanan,
  labelZona,
  penandaPenerusan,
  penandaTindakLanjut,
  susunWaktuMulai,
  type SebabUbahJadwal,
  teksTanpaIntegrasi,
  zonaDikenal,
} from "../../lib/pesanan-korporat/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { GrupPilihan } from "../pemulihan/GrupPilihan.tsx";
import { KonfirmasiAksi } from "../pemulihan/KonfirmasiAksi.tsx";
import { KehadiranPesananKorporat } from "./KehadiranPesananKorporat.tsx";
import { RingkasanHasilPesananKorporat } from "./RingkasanHasilPesananKorporat.tsx";
import { Halaman } from "../Halaman.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DetailPesananKorporatProps {
  readonly csrfToken: string;
  readonly pesananId: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPesananKorporat;
}

/**
 * Detail pesanan korporat, penetapan jadwal, dan perubahan jadwal untuk Layanan Pelanggan (US-1911 AC1, AC2; TD-738;
 * KEPUTUSAN-1791). Jadwal diisi dalam zona waktu klinik pelaksana (AB-40) dan ditetapkan untuk pesanan Lunas, menunggu
 * jadwal; pesanan Terjadwal dapat diubah jadwalnya dengan sebab berkode (catatan internal, tidak tampil ke HR atau
 * peserta). Klinik yang integrasinya tidak Aktif diberi pemberitahuan (TD-740(f)); pesan ke klinik yang tidak diterima
 * ditandai "Perlu tindak lanjut" (US-1917 AC2, TD-740(a)). Pesanan Terjadwal atau Selesai menampilkan pencatatan
 * kehadiran dari laporan klinik (US-1912, KEPUTUSAN-1788). Otorisasi dan aturan status tetap di API Rust.
 */
export function DetailPesananKorporat({ csrfToken, pesananId, klien }: DetailPesananKorporatProps) {
  const api = useMemo(() => klien ?? buatKlienPesananKorporat(csrfToken), [klien, csrfToken]);
  const [d, setD] = useState<Detail | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [tanggal, setTanggal] = useState("");
  const [jam, setJam] = useState("");
  /** Isian perubahan jadwal terbuka (pesanan Terjadwal). */
  const [ubah, setUbah] = useState(false);
  const [sebab, setSebab] = useState<SebabUbahJadwal | "">("");
  const [galatSebab, setGalatSebab] = useState<string | null>(null);
  const [galatIsian, setGalatIsian] = useState<string | null>(null);
  const [konfirmasi, setKonfirmasi] = useState<string | null>(null);
  const [galatAksi, setGalatAksi] = useState<Gagal | null>(null);
  /** Naik setiap kehadiran tersimpan: panel ringkasan hasil memuat ulang daftar Hadir (KEPUTUSAN-2813). */
  const [versiKehadiran, setVersiKehadiran] = useState(0);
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
        <PesanGalat galat={galat} />
      </Alert>
    );
  }
  if (d === null) return <Card loading aria-label="Memuat pesanan" />;

  const o = d.order;
  const status = labelStatusPesanan(o.status);
  const penerusan = penandaPenerusan(o.partner_integration.forwarded_automatically);
  const zona = d.partner_time_zone;
  const dapatDijadwalkan = o.status === "paid_awaiting_schedule";
  const jadwal = d.schedule ?? null;
  const dapatDiubah = o.status === "scheduled" && jadwal !== null && zonaDikenal(zona);
  const tindakLanjut = penandaTindakLanjut(o.forwarding_issue);
  const perubahan = d.schedule_changes;

  const periksa = (tombol: HTMLButtonElement): void => {
    setGalatAksi(null);
    setInfo(null);
    const mulai = susunWaktuMulai(tanggal, jam, zona);
    const salahSebab = ubah && sebab === "" ? "Pilih sebab perubahan jadwal." : null;
    setGalatSebab(salahSebab);
    if (mulai === null) {
      setGalatIsian("Isi tanggal dan jam mulai pelaksanaan.");
      return;
    }
    if (new Date(mulai).getTime() <= Date.now()) {
      setGalatIsian("Waktu mulai harus setelah saat ini.");
      return;
    }
    if (ubah && jadwal !== null && new Date(mulai).getTime() === new Date(jadwal.starts_at).getTime()) {
      setGalatIsian("Waktu mulai sama dengan jadwal sekarang.");
      return;
    }
    if (salahSebab !== null) return;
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
    const mengubah = ubah && jadwal !== null && sebab !== "";
    const h = mengubah
      ? await api.ubahJadwal(o.corporate_order_id, konfirmasi, sebab, jadwal.revision)
      : await api.jadwalkan(o.corporate_order_id, konfirmasi);
    setSibuk(false);
    setKonfirmasi(null);
    if (!h.ok) {
      const pesanIsian = h.isian["starts_at"];
      if (pesanIsian === undefined) setGalatAksi(h);
      else setGalatIsian(pesanIsian);
      return;
    }
    const waktu = formatJadwal(h.data.schedule.starts_at, h.data.schedule.time_zone);
    setInfo(mengubah ? `Jadwal diubah menjadi ${waktu}. HR dan peserta tertaut diberi tahu.` : `Jadwal tersimpan: ${waktu}. Pesanan kini Terjadwal.`);
    setUbah(false);
    setSebab("");
    setTanggal("");
    setJam("");
    await muat();
  };

  const batalUbah = (): void => {
    setUbah(false);
    setSebab("");
    setGalatSebab(null);
    setGalatIsian(null);
    setGalatAksi(null);
    setKonfirmasi(null);
  };

  const tempat = o.location_kind === "onsite" ? (o.onsite_address ?? "-") : o.partner_name;
  const isianWaktu = (
    <div className="bo-dua">
      <TextField
        label={ubah ? "Tanggal pelaksanaan baru" : "Tanggal pelaksanaan"}
        type="date"
        value={tanggal}
        invalid={galatIsian !== null}
        onChange={(e) => {
          setTanggal(e.target.value);
          setGalatIsian(null);
        }}
      />
      <TextField
        label={`${ubah ? "Jam mulai baru" : "Jam mulai"} (${labelZona(zona)})`}
        type="time"
        value={jam}
        {...(galatIsian === null ? {} : { error: galatIsian })}
        onChange={(e) => {
          setJam(e.target.value);
          setGalatIsian(null);
        }}
      />
    </div>
  );
  const galatSimpan =
    galatAksi === null ? null : (
      <Alert variant="danger" title={ubah ? "Jadwal tidak diubah" : "Jadwal tidak tersimpan"}>
        <PesanGalat galat={galatAksi} />
      </Alert>
    );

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
      {tindakLanjut === null ? null : (
        <Alert variant="warning" title="Perlu tindak lanjut: pesan ke klinik belum diterima">
          {`${tindakLanjut.keterangan}. Hubungi ${o.partner_name} untuk memastikan pesanan dan jadwal diterima. Bila klinik tidak dapat melaksanakan, sepakati jadwal baru dengan klinik dan HR lalu ubah jadwal di halaman ini; bila pesanan tidak dapat dilaksanakan, minta Keuangan mengajukan penutupan manual.`}
        </Alert>
      )}
      {o.partner_integration.forwarded_automatically ? null : (
        <Alert variant="warning" title="Klinik belum terintegrasi">
          {teksTanpaIntegrasi(o.partner_name, o.partner_integration)}
        </Alert>
      )}
      {info === null ? null : (
        <Alert variant="success" title="Jadwal tersimpan">
          {info}
        </Alert>
      )}
      <div className="bo-dua">
        <div className="bo-panel">
          <h2>Jadwal pelaksanaan</h2>
          {jadwal !== null ? (
            <>
              <dl className="bo-dl">
                <dt>Waktu mulai</dt>
                <dd>{formatJadwal(jadwal.starts_at, jadwal.time_zone)}</dd>
                <dt>Lokasi</dt>
                <dd>{jadwal.location_address}</dd>
                <dt>Ditetapkan</dt>
                <dd>{formatWib(jadwal.scheduled_at)}</dd>
                {jadwal.changed_at === null || jadwal.changed_at === undefined ? null : (
                  <>
                    <dt>Terakhir diubah</dt>
                    <dd>{formatWib(jadwal.changed_at)}</dd>
                  </>
                )}
              </dl>
              {dapatDiubah && !ubah ? (
                <div className="bo-aksi">
                  <Button
                    variant="secondary"
                    onClick={() => {
                      setInfo(null);
                      setUbah(true);
                    }}
                  >
                    Ubah jadwal
                  </Button>
                </div>
              ) : null}
              {o.status === "scheduled" && !zonaDikenal(zona) ? (
                <Alert variant="warning" title="Zona waktu klinik tidak dikenal">
                  {`Zona waktu klinik (${zona}) bukan WIB, WITA, atau WIT, jadi jadwal belum dapat diubah dari halaman ini.`}
                </Alert>
              ) : null}
              {dapatDiubah && ubah ? (
                <section aria-label="Ubah jadwal" className="bo-panel">
                  <h3>Ubah jadwal</h3>
                  <p className="bo-sub">
                    {`Isi jadwal baru yang sudah disepakati dengan klinik dan HR, dalam zona waktu klinik (${labelZona(zona)}). Lokasi tidak berubah. Sebab perubahan hanya tercatat untuk Ruang Sehat; HR dan peserta melihat "Jadwal diubah" beserta jadwal barunya.`}
                  </p>
                  {isianWaktu}
                  <GrupPilihan
                    legenda="Sebab perubahan"
                    nama="sebab"
                    opsi={SEBAB_UBAH_JADWAL.map((k) => ({ kode: k, label: labelSebabUbahJadwal(k) }))}
                    nilai={sebab}
                    onUbah={(k) => {
                      setSebab(k);
                      setGalatSebab(null);
                    }}
                    {...(galatSebab === null ? {} : { galat: galatSebab })}
                  />
                  {konfirmasi === null ? (
                    <div className="bo-aksi">
                      <Button variant="secondary" onClick={batalUbah}>
                        Batal
                      </Button>
                      <Button
                        onClick={(e) => {
                          periksa(e.currentTarget);
                        }}
                      >
                        Lanjutkan
                      </Button>
                    </div>
                  ) : (
                    <KonfirmasiAksi judul="Ubah jadwal ini?" labelAksi="Simpan perubahan" varian="primary" sibuk={sibuk} onBatal={tutup} onKirim={() => void simpan()}>
                      <p>
                        {`Dari ${formatJadwal(jadwal.starts_at, jadwal.time_zone)} menjadi ${formatJadwal(konfirmasi, zona)} di ${tempat}. Sebab: ${sebab === "" ? "-" : labelSebabUbahJadwal(sebab)}. HR dan peserta tertaut diberi tahu.`}
                        {o.partner_integration.forwarded_automatically
                          ? " Perubahan diteruskan otomatis ke sistem klinik."
                          : " Perubahan ini tidak diteruskan otomatis ke sistem klinik; kabari klinik secara manual."}
                      </p>
                    </KonfirmasiAksi>
                  )}
                  {galatSimpan}
                </section>
              ) : null}
              {perubahan.length === 0 ? null : (
                <>
                  <h3>Riwayat perubahan jadwal</h3>
                  <ol className="bo-riwayat" aria-label="Riwayat perubahan jadwal">
                    {perubahan.map((c) => (
                      <li key={c.revision}>
                        <div>
                          {`${formatJadwal(c.previous_starts_at, c.time_zone)} → ${formatJadwal(c.starts_at, c.time_zone)}`}
                          <span className="bo-sub">{`Sebab: ${labelSebabUbahJadwal(c.reason_code)} · diubah ${formatWib(c.changed_at)}`}</span>
                        </div>
                      </li>
                    ))}
                  </ol>
                </>
              )}
            </>
          ) : dapatDijadwalkan ? (
            zonaDikenal(zona) ? (
              <>
                <p className="bo-sub">
                  Catat jadwal yang sudah dikonfirmasi klinik. Jam diisi dalam zona waktu klinik ({labelZona(zona)}). Bila klinik atau perusahaan meminta
                  perubahan sesudah disimpan, jadwal dapat diubah dari halaman ini.
                </p>
                {isianWaktu}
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
                      {formatJadwal(konfirmasi, zona)} di {tempat}. HR dan peserta tertaut melihat jadwal ini.
                      {o.partner_integration.forwarded_automatically ? null : " Jadwal ini tidak diteruskan otomatis ke sistem klinik; hubungi klinik secara manual."}
                    </p>
                  </KonfirmasiAksi>
                )}
                {galatSimpan}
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
      {o.status === "scheduled" || o.status === "completed" ? (
        <KehadiranPesananKorporat
          klien={api}
          pesananId={o.corporate_order_id}
          onTersimpan={() => {
            setVersiKehadiran((v) => v + 1);
          }}
        />
      ) : null}
      {o.status === "scheduled" || o.status === "completed" ? (
        <RingkasanHasilPesananKorporat klien={api} pesananId={o.corporate_order_id} versiKehadiran={versiKehadiran} />
      ) : null}
    </Halaman>
  );
}
