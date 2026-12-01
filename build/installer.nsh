; pqTERM — instalator ufa własnemu certyfikatowi podpisu (self-signed, bez CA).
; certutil -user pisze do magazynów bieżącego użytkownika; -f nie pokazuje okienka.
; Root jest potrzebny, żeby podpis był "Valid"; TrustedPublisher — żeby Windows
; pokazywał wydawcę bez ostrzeżenia przy uruchamianiu.
!macro customInstall
  IfFileExists "$INSTDIR\pqterm-selfsigned.cer" 0 pq_skip_trust
    nsExec::ExecToLog 'certutil -user -addstore -f Root "$INSTDIR\pqterm-selfsigned.cer"'
    Pop $0
    nsExec::ExecToLog 'certutil -user -addstore -f TrustedPublisher "$INSTDIR\pqterm-selfsigned.cer"'
    Pop $0
  pq_skip_trust:
!macroend
