use super::{
    account::Profile, Agent, CodexPermission, Conversation, HarnessRoute, Provider, Settings,
};

#[derive(Clone, Copy)]
pub(crate) enum Connection<'a> {
    ClaudeLocal,
    Harness(HarnessRoute),
    Account(&'a Profile),
    Api(&'a Provider),
}

impl Connection<'_> {
    pub(crate) fn id(&self) -> String {
        match self {
            Self::ClaudeLocal => "claude:local".into(),
            Self::Harness(HarnessRoute::Account) => "deepseek:local".into(),
            Self::Harness(HarnessRoute::ApiKey) => "deepseek:api-key".into(),
            Self::Account(p) => format!("account:{}", p.id),
            Self::Api(p) => format!("provider:{}", p.id),
        }
    }
}

impl Settings {
    pub(crate) fn connections<'a: 'b, 'b>(
        &'a self,
        agent: &'b Agent,
    ) -> impl Iterator<Item = Connection<'a>> + 'b {
        let local = self.local.get(&agent.id());
        let profiles = local
            .filter(|_| matches!(agent, Agent::Codex | Agent::Claude | Agent::DeepSeek))
            .into_iter()
            .flat_map(|l| l.accounts.iter());
        (*agent == Agent::Claude)
            .then_some(Connection::ClaudeLocal)
            .into_iter()
            .chain(
                [HarnessRoute::Account, HarnessRoute::ApiKey]
                    .into_iter()
                    .filter(|_| *agent == Agent::DeepSeek)
                    .map(Connection::Harness),
            )
            .chain(profiles.map(Connection::Account))
            .chain(
                self.providers
                    .iter()
                    .filter(move |p| self.accepts(agent, p))
                    .map(Connection::Api),
            )
    }

    pub(crate) fn connection_choices(&self, agent: &Agent) -> Vec<(String, String)> {
        self.connections(agent)
            .filter_map(|c| {
                let name = match c {
                    Connection::ClaudeLocal | Connection::Harness(HarnessRoute::Account) => {
                        if self
                            .local
                            .get(&agent.id())
                            .is_some_and(|l| l.cli_active_account.is_some())
                        {
                            "原本机账号"
                        } else {
                            "本机登录账号"
                        }
                    }
                    Connection::Harness(HarnessRoute::ApiKey) => "本机 API Key",
                    Connection::Account(p) if p.needs_login => return None,
                    Connection::Account(p) => &p.name,
                    Connection::Api(p) => &p.name,
                };
                Some((c.id(), name.to_owned()))
            })
            .collect()
    }

    pub(crate) fn set_default_connection(
        &mut self,
        agent: &Agent,
        key: Option<&str>,
    ) -> Result<(), String> {
        if let Some(key) = key {
            if !self
                .connection_choices(agent)
                .iter()
                .any(|(id, _)| id == key)
            {
                return Err("请先选择可用的账号。".into());
            }
        }
        self.local.entry(agent.id()).or_default().default_connection = key.map(str::to_owned);
        Ok(())
    }

    pub(crate) fn clear_removed_defaults(&mut self) {
        let removed: Vec<_> = self
            .targets()
            .filter_map(|agent| {
                let id = agent.id();
                let key = self.local.get(&id)?.default_connection.as_ref()?;
                (!self.connections(&agent).any(|c| c.id() == *key)).then_some(id)
            })
            .collect();
        for agent in removed {
            if let Some(local) = self.local.get_mut(&agent) {
                local.default_connection = None;
            }
        }
    }

    pub fn new_conversation(&self, agent: Agent) -> Conversation {
        let local = self.local.get(&agent.id());
        let default = local
            .and_then(|l| l.default_connection.as_deref())
            .and_then(|key| self.connections(&agent).find(|c| c.id() == key));
        let mut chat = Conversation {
            harness: (agent == Agent::DeepSeek).then_some(HarnessRoute::Account),
            agent,
            ..Default::default()
        };
        if let Some(connection) = default {
            chat.select_connection(self, connection, CodexPermission::default());
        } else if chat.agent == Agent::Api {
            let mut compatible = self
                .providers
                .iter()
                .filter(|p| self.accepts(&chat.agent, p));
            chat.provider = compatible
                .next()
                .filter(|_| compatible.next().is_none())
                .map(|p| p.id.clone());
        } else if let Some(local) = local {
            if chat.agent == Agent::Codex {
                chat.provider.clone_from(&local.cli_provider);
            }
            if chat.provider.is_none()
                && matches!(chat.agent, Agent::Claude | Agent::DeepSeek | Agent::Codex)
            {
                chat.account_id = local.cli_active_account;
            }
        }
        chat.set_permission(self, CodexPermission::default());
        chat
    }
}

impl Conversation {
    pub(crate) fn select_connection(
        &mut self,
        settings: &Settings,
        picked: Connection<'_>,
        permission: CodexPermission,
    ) {
        let (account, provider, harness) = match picked {
            Connection::ClaudeLocal => (None, None, None),
            Connection::Harness(route) => (None, None, Some(route)),
            Connection::Account(p) => (
                Some(p.id),
                None,
                (self.agent == Agent::DeepSeek).then_some(HarnessRoute::Account),
            ),
            Connection::Api(p) => (None, Some(p.id.clone()), None),
        };
        if self.account_id != account || self.provider != provider || self.harness != harness {
            self.account_id = account;
            self.provider = provider;
            self.harness = harness;
            if self.agent == Agent::DeepSeek {
                self.model.clear();
            }
            self.effort.clear();
            self.fast = None;
            self.audio_input = false;
            self.set_permission(settings, permission);
        }
    }
}
