//! Regras de admissão em uma sala. Puras, para serem testadas sem rede.

use serde::{Deserialize, Serialize};

const MAX_NAME_CHARS: usize = 32;

/// O que o usuário já decidiu sobre um dispositivo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub enum Trust {
    #[default]
    Unknown,
    Trusted,
    Blocked,
}

/// Situação do convite apresentado por quem quer entrar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proof {
    Valid,
    /// Veio pela lista da rede local, sem convite.
    Missing,
    Invalid,
}

/// Situação da senha da sala.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordCheck {
    /// A sala não tem senha.
    NotSet,
    Missing,
    Wrong,
    Correct,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum DenyReason {
    #[error("convite inválido, vencido ou revogado")]
    InvalidInvite,
    #[error("o anfitrião não aceitou a entrada")]
    Rejected,
    #[error("esta sala pede uma senha")]
    PasswordRequired,
    #[error("senha incorreta")]
    WrongPassword,
    #[error("a sala está cheia")]
    Full,
    #[error("muitas tentativas, aguarde um minuto")]
    TooManyAttempts,
    #[error("versão incompatível do Veyra")]
    IncompatibleVersion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    Admit,
    AskHost,
    Deny(DenyReason),
}

#[derive(Debug, Clone, Copy)]
pub struct Request {
    pub trust: Trust,
    pub proof: Proof,
    pub password: PasswordCheck,
    /// O anfitrião quer decidir sobre cada desconhecido, mesmo com a senha certa.
    pub approval: bool,
    /// O anfitrião já aceitou este dispositivo nesta sala.
    pub approved_before: bool,
    /// O anfitrião tirou este dispositivo da sala. Só ele pode deixá-lo voltar.
    pub removed: bool,
    pub room_visible: bool,
    pub room_full: bool,
}

/// O convite nunca basta sozinho. Um desconhecido passa pelo anfitrião ou, se ele
/// dispensou a aprovação, precisa da senha.
pub fn admit(request: Request) -> Admission {
    let Request { trust, proof, password, approval, approved_before, removed, room_visible, room_full } = request;
    if trust == Trust::Blocked {
        // Mesma resposta de uma recusa comum, para não revelar o bloqueio.
        return Admission::Deny(DenyReason::Rejected);
    }
    // Quem já foi aceito volta após uma queda, mesmo se o convite venceu no meio.
    if !approved_before && (proof == Proof::Invalid || (proof == Proof::Missing && !room_visible)) {
        return Admission::Deny(DenyReason::InvalidInvite);
    }
    // Só depois do convite, para não revelar a estranhos que a sala existe.
    if !approved_before {
        match password {
            PasswordCheck::Missing => return Admission::Deny(DenyReason::PasswordRequired),
            PasswordCheck::Wrong => return Admission::Deny(DenyReason::WrongPassword),
            PasswordCheck::NotSet | PasswordCheck::Correct => {}
        }
    }
    if room_full {
        return Admission::Deny(DenyReason::Full);
    }
    let known = trust == Trust::Trusted && proof == Proof::Valid;
    let open = !approval && password == PasswordCheck::Correct;
    if approved_before || (!removed && (known || open)) {
        Admission::Admit
    } else {
        Admission::AskHost
    }
}

/// Nome vindo da rede, seguro para mostrar: sem controles, sem truques de direção de texto.
pub fn clean_name(name: &str) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
    };
    let visible: String = name.chars().filter(|c| !hidden(*c)).take(MAX_NAME_CHARS).collect();
    match visible.trim() {
        "" => "Sem nome".into(),
        name => name.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: Request = Request {
        trust: Trust::Unknown,
        proof: Proof::Valid,
        password: PasswordCheck::NotSet,
        approval: true,
        approved_before: false,
        removed: false,
        room_visible: false,
        room_full: false,
    };

    #[test]
    fn an_invite_alone_never_admits_a_stranger() {
        assert_eq!(admit(BASE), Admission::AskHost);
        assert_eq!(admit(Request { trust: Trust::Trusted, ..BASE }), Admission::Admit);
    }

    #[test]
    fn without_invite_only_a_visible_room_can_be_asked() {
        let request = Request { proof: Proof::Missing, ..BASE };
        assert_eq!(admit(request), Admission::Deny(DenyReason::InvalidInvite));
        for trust in [Trust::Unknown, Trust::Trusted] {
            assert_eq!(admit(Request { room_visible: true, trust, ..request }), Admission::AskHost);
        }
    }

    #[test]
    fn a_password_is_required_from_everyone_new() {
        for trust in [Trust::Unknown, Trust::Trusted] {
            let request = Request { trust, approval: false, ..BASE };
            let with = |password| admit(Request { password, ..request });
            assert_eq!(with(PasswordCheck::Missing), Admission::Deny(DenyReason::PasswordRequired));
            assert_eq!(with(PasswordCheck::Wrong), Admission::Deny(DenyReason::WrongPassword));
            assert_eq!(with(PasswordCheck::Correct), Admission::Admit);
        }
        let back = Request { password: PasswordCheck::Missing, approved_before: true, ..BASE };
        assert_eq!(admit(back), Admission::Admit);
        // Quem não tem convite nem fica sabendo da senha.
        let stranger = Request { password: PasswordCheck::Missing, proof: Proof::Invalid, ..BASE };
        assert_eq!(admit(stranger), Admission::Deny(DenyReason::InvalidInvite));
    }

    #[test]
    fn skipping_approval_needs_a_password() {
        assert_eq!(admit(Request { approval: false, ..BASE }), Admission::AskHost);
        assert_eq!(admit(Request { password: PasswordCheck::Correct, ..BASE }), Admission::AskHost);
    }

    #[test]
    fn whoever_was_removed_must_ask_again() {
        let request = Request { removed: true, approval: false, password: PasswordCheck::Correct, ..BASE };
        assert_eq!(admit(request), Admission::AskHost);
        assert_eq!(admit(Request { trust: Trust::Trusted, ..request }), Admission::AskHost);
    }

    #[test]
    fn blocking_wins_over_everything() {
        let request = Request { trust: Trust::Blocked, approved_before: true, ..BASE };
        assert_eq!(admit(request), Admission::Deny(DenyReason::Rejected));
    }

    #[test]
    fn approved_devices_return_even_after_the_invite_is_revoked() {
        let request = Request { proof: Proof::Invalid, approved_before: true, ..BASE };
        assert_eq!(admit(request), Admission::Admit);
        assert_eq!(admit(Request { proof: Proof::Invalid, ..BASE }), Admission::Deny(DenyReason::InvalidInvite));
        assert_eq!(admit(Request { room_full: true, ..request }), Admission::Deny(DenyReason::Full));
    }

    #[test]
    fn names_from_the_network_are_sanitized() {
        assert_eq!(clean_name("  Ana\u{202E}\n\u{1b}[31m "), "Ana[31m");
        assert_eq!(clean_name("\u{200B}\t"), "Sem nome");
        assert_eq!(clean_name(&"é".repeat(99)).chars().count(), 32);
    }
}
