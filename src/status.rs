use super::*;
impl Relay {
    pub(super) fn status(&mut self, long: bool) -> String {
        let counts = self.engine.snapshot(epoch());
        let mut text=format!("Spot Collector Status\n=====================\nUptime: {}s | Listen: {} | Primary: {}\nClients: {} | Queue-full disconnects: {} | Processing: {}\n",self.start.elapsed().as_secs(),self.cfg.listen_port,self.cfg.servers[0].name,self.clients.len(),self.stats.drops,self.cfg.spot_processing.enabled);
        for (s, l) in self.cfg.servers.iter().zip(&self.links) {
            text += &format!(
                "{} {} {} {} {} {} {} {}\n",
                s.name,
                if !s.enabled {
                    "Disabled"
                } else if l.login {
                    "Login sent"
                } else if l.up.is_some() {
                    "TCP up"
                } else {
                    "Down"
                },
                l.parsed,
                l.selected,
                l.repeats,
                l.rejected,
                l.held,
                if long { &s.note } else { "" }
            )
        }
        text += &format!("{counts:?}\n");
        text
    }
}
