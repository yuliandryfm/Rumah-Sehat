<#import "template.ftl" as layout>
<#import "rs-icons.ftl" as icon>
<#-- Halaman kode WhatsApp (autentikator rs-wa-otp-form, ADR-032 butir 3, A32-T4). Fungsional: satu isian kode, tombol
     masuk, tombol kirim ulang (jeda 60 detik diperiksa server). Tata letak dan hitung mundur final milik A32-T8.
     Petunjuk nomor hanya empat digit terakhir (rsWaHint); nomor lengkap tidak pernah dikirim ke halaman.
     Satu blok umpan balik: galat (kode salah, kedaluwarsa, belum terkirim) role=alert, info (terkirim, tunggu) role=status. -->
<@layout.registrationLayout displayMessage=false rsSplit=true; section>
<!-- template: login-rs-wa-otp.ftl (ruang-sehat-korporat) -->
    <#if section = "header">
        ${msg("rsWaJudul")}
    <#elseif section = "rsIntro">
        <p class="rs-panel-form__bantuan"><#if rsWaHint??>${msg("rsWaBantuan", rsWaHint)}<#else>${msg("rsWaBantuanTanpaNomor")}</#if></p>
    <#elseif section = "form">
        <#assign rsGagalKode = messagesPerField.existsError('otp')>
        <form id="kc-rs-wa-otp-form" class="rs-form" onsubmit="login.disabled = true; return true;" action="${url.loginAction}" method="post" novalidate="novalidate">
            <div class="rs-kolom">
                <label for="otp" class="rs-label">${msg("rsWaLabelKode")}</label>
                <div class="rs-isian">
                    <span class="rs-isian__ikon"><@icon.material name="lock" /></span>
                    <input id="otp" name="otp" type="text" class="rs-input" autocomplete="one-time-code" inputmode="text" maxlength="6" autocapitalize="characters" spellcheck="false" required autofocus<#if rsGagalKode || (message?has_content && message.type == 'error')> aria-describedby="kc-rs-wa-feedback"</#if>>
                </div>
            </div>

            <div id="kc-rs-wa-feedback">
                <#if rsGagalKode>
                    <div id="kc-rs-wa-error" class="rs-umpan rs-umpan--galat" role="alert">
                        <p class="kc-feedback-text">${kcSanitize(messagesPerField.get('otp'))?no_esc}</p>
                    </div>
                <#elseif message?has_content>
                    <div id="kc-rs-wa-${(message.type == 'error')?then('error', 'notice')}" class="rs-umpan rs-umpan--${message.type}" role="${(message.type == 'error')?then('alert', 'status')}">
                        <p class="kc-feedback-text">${kcSanitize(message.summary)?no_esc}</p>
                    </div>
                </#if>
            </div>

            <div class="rs-aksi">
                <button id="kc-login" name="login" type="submit" class="rs-tombol rs-tombol--utama">
                    <span>${msg("rsWaTombolMasuk")}</span>
                    <@icon.material name="arrow_forward" size=18 />
                </button>
                <button id="kc-rs-wa-resend" name="resend" value="1" type="submit" formnovalidate class="rs-tombol rs-tombol--sekunder">
                    <span>${msg("rsWaTombolKirimUlang")}</span>
                </button>
            </div>
        </form>
    <#elseif section = "rsFooter">
        <div class="rs-kaki">
            <div class="rs-keamanan">
                <span class="rs-keamanan__ikon"><@icon.material name="shield_lock" size=18 /></span>
                <span>${msg("rsCatatanKeamanan")}</span>
            </div>
        </div>
    </#if>
</@layout.registrationLayout>
