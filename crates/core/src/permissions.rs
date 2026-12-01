//! Discord permission bits and the channel permission calculation.
//!
//! The algorithm follows Discord's documented order: owner, then the
//! `@everyone` role and member roles, administrator override, then channel
//! overwrites for `@everyone`, member roles and the member, in that order.

use std::ops::{BitAnd, BitOr, BitOrAssign, Not};

use serde::{Deserialize, Deserializer};

use crate::model::{Id, OverwriteKind, PermissionOverwrite};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Permissions(pub u64);

impl Permissions {
    pub const NONE: Self = Self(0);
    pub const ALL: Self = Self(u64::MAX);

    pub const ADMINISTRATOR: Self = Self(1 << 3);
    pub const ADD_REACTIONS: Self = Self(1 << 6);
    pub const VIEW_CHANNEL: Self = Self(1 << 10);
    pub const SEND_MESSAGES: Self = Self(1 << 11);
    pub const ATTACH_FILES: Self = Self(1 << 15);
    pub const READ_MESSAGE_HISTORY: Self = Self(1 << 16);
    pub const MENTION_EVERYONE: Self = Self(1 << 17);
    pub const CONNECT: Self = Self(1 << 20);
    pub const SPEAK: Self = Self(1 << 21);
    pub const SEND_MESSAGES_IN_THREADS: Self = Self(1 << 38);

    /// What you can do in a DM or group DM. There are no roles there.
    pub const DM: Self = Self(
        Self::VIEW_CHANNEL.0
            | Self::SEND_MESSAGES.0
            | Self::READ_MESSAGE_HISTORY.0
            | Self::ADD_REACTIONS.0
            | Self::ATTACH_FILES.0
            | Self::CONNECT.0
            | Self::SPEAK.0,
    );

    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl BitOr for Permissions {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for Permissions {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for Permissions {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
}

impl Not for Permissions {
    type Output = Self;
    fn not(self) -> Self {
        Self(!self.0)
    }
}

/// Discord sends permission bitfields as strings, older payloads as numbers.
impl<'de> Deserialize<'de> for Permissions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Str(String),
            Num(u64),
        }
        match Raw::deserialize(deserializer)? {
            Raw::Num(n) => Ok(Self(n)),
            Raw::Str(s) => s.parse().map(Self).map_err(serde::de::Error::custom),
        }
    }
}

/// Who we're calculating permissions for, inside one guild.
pub struct Member<'a> {
    pub user_id: &'a str,
    pub guild_id: &'a str,
    pub owner_id: Option<&'a str>,
    pub roles: &'a [Id],
}

impl Member<'_> {
    fn is_owner(&self) -> bool {
        self.owner_id == Some(self.user_id)
    }
}

/// Guild-wide permissions. `role_permissions` looks up a role's permissions
/// by id; the `@everyone` role has the guild's id.
pub fn guild_permissions(
    member: &Member<'_>,
    role_permissions: impl Fn(&str) -> Option<Permissions>,
) -> Permissions {
    if member.is_owner() {
        return Permissions::ALL;
    }
    let mut permissions = role_permissions(member.guild_id).unwrap_or_default();
    for role in member.roles {
        permissions |= role_permissions(role).unwrap_or_default();
    }
    if permissions.contains(Permissions::ADMINISTRATOR) {
        return Permissions::ALL;
    }
    permissions
}

/// Applies a channel's overwrites on top of the guild-wide permissions.
pub fn channel_permissions(
    base: Permissions,
    member: &Member<'_>,
    overwrites: &[PermissionOverwrite],
) -> Permissions {
    if base.contains(Permissions::ADMINISTRATOR) || base == Permissions::ALL {
        return Permissions::ALL;
    }
    let mut permissions = base;
    let apply = |permissions: &mut Permissions, allow: Permissions, deny: Permissions| {
        *permissions = (*permissions & !deny) | allow;
    };

    if let Some(everyone) = overwrites
        .iter()
        .find(|o| o.kind == OverwriteKind::Role && o.id == member.guild_id)
    {
        apply(&mut permissions, everyone.allow, everyone.deny);
    }

    let (mut allow, mut deny) = (Permissions::NONE, Permissions::NONE);
    for overwrite in overwrites
        .iter()
        .filter(|o| o.kind == OverwriteKind::Role && member.roles.contains(&o.id))
    {
        allow |= overwrite.allow;
        deny |= overwrite.deny;
    }
    apply(&mut permissions, allow, deny);

    if let Some(own) = overwrites
        .iter()
        .find(|o| o.kind == OverwriteKind::Member && o.id == member.user_id)
    {
        apply(&mut permissions, own.allow, own.deny);
    }

    // Without VIEW_CHANNEL nothing else in the channel applies.
    if !permissions.contains(Permissions::VIEW_CHANNEL) {
        return Permissions::NONE;
    }
    permissions
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    const GUILD: &str = "100";
    const ME: &str = "1";
    const MOD: &str = "200";

    fn roles() -> HashMap<&'static str, Permissions> {
        HashMap::from([
            (
                GUILD,
                Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES,
            ),
            (MOD, Permissions::ADD_REACTIONS),
            ("300", Permissions::ADMINISTRATOR),
        ])
    }

    fn overwrite(
        id: &str,
        kind: OverwriteKind,
        allow: Permissions,
        deny: Permissions,
    ) -> PermissionOverwrite {
        PermissionOverwrite {
            id: id.into(),
            kind,
            allow,
            deny,
        }
    }

    fn member<'a>(roles: &'a [Id], owner: Option<&'a str>) -> Member<'a> {
        Member {
            user_id: ME,
            guild_id: GUILD,
            owner_id: owner,
            roles,
        }
    }

    #[test]
    fn parses_string_and_number() {
        let from_str: Permissions = serde_json::from_str(r#""3072""#).unwrap();
        let from_num: Permissions = serde_json::from_str("3072").unwrap();
        assert_eq!(from_str, from_num);
        assert!(from_str.contains(Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES));
    }

    #[test]
    fn everyone_and_member_roles_combine() {
        let roles_map = roles();
        let my_roles = vec![MOD.to_owned()];
        let perms = guild_permissions(&member(&my_roles, None), |id| roles_map.get(id).copied());
        assert!(perms.contains(Permissions::SEND_MESSAGES | Permissions::ADD_REACTIONS));
        assert!(!perms.contains(Permissions::ADMINISTRATOR));
    }

    #[test]
    fn owner_and_admin_get_everything() {
        let roles_map = roles();
        let lookup = |id: &str| roles_map.get(id).copied();
        assert_eq!(
            guild_permissions(&member(&[], Some(ME)), lookup),
            Permissions::ALL
        );
        let admin = vec!["300".to_owned()];
        assert_eq!(
            guild_permissions(&member(&admin, None), lookup),
            Permissions::ALL
        );
    }

    #[test]
    fn overwrites_apply_in_order() {
        let my_roles = vec![MOD.to_owned()];
        let m = member(&my_roles, None);
        let base = Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES;
        let overwrites = vec![
            // @everyone can't talk here...
            overwrite(
                GUILD,
                OverwriteKind::Role,
                Permissions::NONE,
                Permissions::SEND_MESSAGES,
            ),
            // ...but mods can.
            overwrite(
                MOD,
                OverwriteKind::Role,
                Permissions::SEND_MESSAGES,
                Permissions::NONE,
            ),
        ];
        assert!(channel_permissions(base, &m, &overwrites).contains(Permissions::SEND_MESSAGES));

        // A member overwrite beats role overwrites.
        let mut with_member = overwrites.clone();
        with_member.push(overwrite(
            ME,
            OverwriteKind::Member,
            Permissions::NONE,
            Permissions::SEND_MESSAGES,
        ));
        assert!(!channel_permissions(base, &m, &with_member).contains(Permissions::SEND_MESSAGES));
    }

    #[test]
    fn hidden_channel_has_no_permissions() {
        let m = member(&[], None);
        let base = Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES;
        let overwrites = vec![overwrite(
            GUILD,
            OverwriteKind::Role,
            Permissions::NONE,
            Permissions::VIEW_CHANNEL,
        )];
        assert_eq!(
            channel_permissions(base, &m, &overwrites),
            Permissions::NONE
        );
    }
}
