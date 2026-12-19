<#import "template.ftl" as layout>
<#-- Halaman verifikasi WhatsApp mode reverse realm pasien dan nakes (rs-wa-otp-form factor-mode=reverse, dan required
     action rs-wa-enroll mode reverse untuk mendaftarkan nomor; ADR-037, CR-062, TD-771). Kontrak sama dengan tema
     ruang-sehat-korporat (ID formulir, nama tombol, atribut provider): kode TIDAK ditampilkan sebagai teks ([USER]
     2026-12-19 10:18), hanya ada di href tautan wa.me (rsWaRvTautan). Petunjuk nomor hanya empat digit terakhir
     (rsWaHint); rsWaRvTujuan = "enroll" = judul dan teks pendaftaran nomor serta tombol Ubah nomor. Tanpa skrip (tema
     Clean Care tanpa skrip tambahan, desain owner 2026-12-18): status diperiksa lewat tombol "Saya sudah mengirim".
     Tantangan tidak aktif: "Buat kode baru" tombol utama (TD-773). Panel simulator hanya bila provider menyatakan
     rsWaRvSimulator (local/staging). -->
<#assign rsDaftar = (rsWaRvTujuan!"") == "enroll">
<#assign rsAktif = rsWaRvAktif!false>
<@layout.registrationLayout displayMessage=false; section>
<!-- template: login-rs-wa-kirim.ftl (ruang-sehat-pasien) -->
    <#if section = "header">
        <#if rsDaftar>${msg("rsWaRvEnrollJudul")}<#else>${msg("rsWaRvJudul")}</#if>
    <#elseif section = "form">
        <#assign rsUtama = "${properties.kcButtonClass!} ${properties.kcButtonPrimaryClass!} ${properties.kcButtonBlockClass!}">
        <#assign rsSekunder = "${properties.kcButtonClass!} ${properties.kcButtonSecondaryClass!} ${properties.kcButtonBlockClass!}">
        <p id="kc-rs-wa-bantuan"><#if rsDaftar><#if rsWaHint??>${msg("rsWaRvEnrollBantuan", rsWaHint)}<#else>${msg("rsWaRvEnrollBantuanTanpaNomor")}</#if><#elseif rsWaHint??>${msg("rsWaRvBantuan", rsWaHint)}<#else>${msg("rsWaRvBantuanTanpaNomor")}</#if></p>
        <form id="kc-rs-wa-kirim-form" class="${properties.kcFormClass!}" action="${url.loginAction}" method="post" novalidate="novalidate" data-rs-wa-tujuan="<#if rsDaftar>enroll<#else>login</#if>" data-rs-wa-aktif="${rsAktif?c}">
            <#if rsAktif>
                <ol class="rs-cc-langkah">
                    <li>${msg("rsWaRvLangkah1")}</li>
                    <li><#if rsWaHint??>${msg("rsWaRvLangkah2", rsWaHint)}<#else>${msg("rsWaRvLangkah2TanpaNomor")}</#if></li>
                    <li>${msg("rsWaRvLangkah3")}</li>
                </ol>
            </#if>

            <div id="kc-rs-wa-feedback">
                <#if message?has_content>
                    <div id="kc-rs-wa-${(message.type == 'error')?then('error', 'notice')}" class="${properties.kcAlertClass!} pf-m-${(message.type == 'error')?then('danger', 'info')}" role="${(message.type == 'error')?then('alert', 'status')}">
                        <div class="${properties.kcAlertIconClass!}"><span class="${(message.type == 'error')?then(properties.kcFeedbackErrorIcon!, properties.kcFeedbackInfoIcon!)}" aria-hidden="true"></span></div>
                        <p class="kc-feedback-text">${kcSanitize(message.summary)?no_esc}</p>
                    </div>
                </#if>
            </div>

            <div class="${properties.kcFormGroupClass!}">
                <#if rsAktif>
                    <#if rsWaRvTautan??>
                        <a id="kc-rs-wa-kirim" class="${rsUtama}" href="${rsWaRvTautan}" target="_blank" rel="noopener noreferrer" referrerpolicy="no-referrer">${msg("rsWaRvTombolKirim")}</a>
                    <#else>
                        <p id="kc-rs-wa-tanpa-nomor" class="rs-cc-bantuan-kecil" role="note">${msg("rsWaRvTanpaNomorBisnis")}</p>
                    </#if>
                    <#-- Tanpa tautan wa.me (nomor bisnis belum ditetapkan) tombol periksa menjadi aksi utama. -->
                    <button id="kc-login" name="login" value="1" type="submit" class="<#if rsWaRvTautan??>${rsSekunder}<#else>${rsUtama}</#if>">${msg("rsWaRvTombolSudah")}</button>
                </#if>
                <button id="kc-rs-wa-restart" name="restart" value="1" type="submit" formnovalidate class="<#if rsAktif>${rsSekunder}<#else>${rsUtama}</#if>">${msg("rsWaRvTombolBaru")}</button>
                <#if rsDaftar>
                    <button id="kc-rs-wa-edit" name="edit" value="1" type="submit" formnovalidate class="${rsSekunder}">${msg("rsWaEnrollTombolUbah")}</button>
                </#if>
            </div>
            <#if rsAktif>
                <p id="kc-rs-wa-berlaku" class="rs-cc-bantuan-kecil">${msg("rsWaRvBerlaku")}</p>
            </#if>
        </form>
        <#if rsWaRvSimulator!false>
            <form id="kc-rs-wa-simulator" class="${properties.kcFormClass!} rs-cc-simulator" action="${url.loginAction}" method="post" novalidate="novalidate">
                <fieldset>
                    <legend>${msg("rsWaRvSimJudul")}</legend>
                    <p class="rs-cc-bantuan-kecil">${msg("rsWaRvSimBantuan")}</p>
                    <div class="${properties.kcFormGroupClass!}">
                        <label for="sim_sender" class="${properties.kcLabelClass!}">${msg("rsWaRvSimNomor")}</label>
                        <input id="sim_sender" name="sim_sender" type="tel" class="${properties.kcInputClass!}" autocomplete="off" inputmode="tel" maxlength="32" placeholder="08xx atau +628xx">
                    </div>
                    <div class="${properties.kcFormGroupClass!}">
                        <label for="sim_text" class="${properties.kcLabelClass!}">${msg("rsWaRvSimTeks")}</label>
                        <textarea id="sim_text" name="sim_text" class="${properties.kcInputClass!}" rows="2" maxlength="1024" spellcheck="false"></textarea>
                    </div>
                    <button id="kc-rs-wa-simulate" name="simulate" value="1" type="submit" class="${rsSekunder}">${msg("rsWaRvSimTombol")}</button>
                </fieldset>
            </form>
        </#if>
        <div id="kc-cs-hint" class="${properties.kcFormGroupClass!}" role="note">
            <p class="rs-cc-catatan"><span class="fas fa-shield-alt rs-cc-catatan__ikon" aria-hidden="true"></span><span>${msg("rsWaRvCatatanKeamanan")}</span></p>
        </div>
    </#if>
</@layout.registrationLayout>
