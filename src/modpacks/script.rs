//! Turns a [`Plan`] into the script Wings runs to install it, and the command that starts it afterwards.

use laravel::prelude::*;
use laravel::str::Uuid;
use serde::{Deserialize, Serialize};

use super::Plan;
use crate::addons::AddonLoader;

/// Holds the id of the install that finished last. Wings doesn't look at how a script ended, so this has to.
pub const MARKER: &str = ".modpack";
/// Everything the script printed. Wings only shows that to admins.
pub const LOG: &str = "modpack-install.log";

const FABRIC_INSTALLER: &str = "1.1.2";
const QUILT_INSTALLER: &str = "0.15.1";

pub struct Install {
    /// What Wings runs the script in.
    pub container: String,
    pub script: String,
    pub startup: String,
    pub image: String,
}

/// What of the server's to keep.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum Keep {
    /// Delete everything first.
    Nothing,
    /// Leave the world, and files the pack doesn't have. Its mods and settings replace what's there.
    Files,
    /// The same, for another version of the pack that's there: `server.properties` stays as it is too.
    Pack,
}

impl Keep {
    /// The script, told what to keep. That isn't part of it, since only the first run may delete everything:
    /// reinstalling later keeps the server's files.
    pub fn apply(self, script: &str) -> String {
        let keep = match self {
            Self::Nothing => "nothing",
            Self::Files => "files",
            Self::Pack => "pack",
        };
        format!("KEEP={keep}\n{script}")
    }
}

pub fn build(plan: &Plan, install_id: Uuid) -> Install {
    let java = plan.java();
    let launch = Launch::of(plan);
    let mut script = String::from(HEADER);

    script.push_str(&format!(
        "echo 'Installing for Minecraft {} with {} {} and Java {java}.'\n",
        plan.game_version,
        plan.loader.name(),
        plan.loader_version
    ));

    if !plan.files.is_empty() {
        // Quotes and control characters are refused when the plan is made, and `'` can't end these.
        script.push_str("cat > \"$WORK/downloads\" <<'__DOWNLOADS__'\n");
        for file in &plan.files {
            script.push_str(&format!("url = \"{}\"\noutput = \"{}\"\n", file.url, file.path));
        }
        script.push_str("__DOWNLOADS__\ncat > \"$WORK/paths\" <<'__PATHS__'\n");
        for file in &plan.files {
            // The `./` keeps a file called like the end marker from ending the list.
            script.push_str(&format!("./{}\n", file.path));
        }
        script.push_str("__PATHS__\ncat > \"$WORK/sums\" <<'__SUMS__'\n");
        for file in &plan.files {
            if let Some(sha1) = &file.sha1 {
                script.push_str(&format!("{sha1}  {}\n", file.path));
            }
        }
        script.push_str("__SUMS__\n");
        script.push_str(&format!("echo 'Files to download: {}'\n", plan.files.len()));
        script.push_str(DOWNLOAD);
    }
    if let Some(archive) = &plan.archive {
        script.push_str(&format!(
            "echo 'Downloading the pack…'\nfetch \"$WORK/pack.zip\" {}\n",
            quote(&archive.url)
        ));
        if let Some(sha1) = &archive.sha1 {
            script.push_str(&format!(
                "echo '{sha1}  pack.zip' | (cd \"$WORK\" && sha1sum -c --quiet -)\n"
            ));
        }
        script.push_str(UNPACK);
        for folder in &archive.folders {
            script.push_str(&format!(
                "cp -a \"$WORK/pack\"/{}/. \"$FILES/\"\n",
                quote(if folder.is_empty() { "." } else { folder })
            ));
        }
        script.push_str("rm -rf \"$WORK/pack\" \"$WORK/pack.zip\"\n");
    }

    script.push_str(&loader(plan));
    script.push_str(match launch {
        Launch::Jar(_) => "",
        Launch::Arguments => ARGUMENTS,
        Launch::OldForge => OLD_FORGE,
    });
    script.push_str(PLACE);
    script.push_str(&format!("echo '{install_id}' > {MARKER}\necho 'Done.'\n"));

    Install {
        container: format!("eclipse-temurin:{java}-jdk"),
        script,
        startup: format!(
            "java -Xms128M -XX:MaxRAMPercentage=95.0 -Dterminal.jline=false -Dterminal.ansi=true {}",
            match launch {
                Launch::Jar(jar) => format!("-jar {jar} nogui"),
                Launch::Arguments => "@modpack_args.txt nogui".to_owned(),
                Launch::OldForge => "-jar modpack_server.jar nogui".to_owned(),
            }
        ),
        image: format!("ghcr.io/pterodactyl/yolks:java_{java}"),
    }
}

/// How the loader is started.
#[derive(Clone, Copy)]
enum Launch {
    Jar(&'static str),
    /// Forge since 1.17 has a long list of arguments instead of a jar. Java 8 can't read them from a file.
    Arguments,
    OldForge,
}

impl Launch {
    fn of(plan: &Plan) -> Self {
        match plan.loader {
            AddonLoader::Fabric => Self::Jar("fabric-server-launch.jar"),
            AddonLoader::Quilt => Self::Jar("quilt-server-launch.jar"),
            _ if super::java_for(&plan.game_version) == 8 => Self::OldForge,
            _ => Self::Arguments,
        }
    }
}

/// Installs the loader into `$FILES`, where nothing of the server's is touched if it fails.
fn loader(plan: &Plan) -> String {
    let (game, version) = (&plan.game_version, &plan.loader_version);
    let run = match plan.loader {
        AddonLoader::Fabric => {
            return format!(
                "echo 'Installing Fabric…'\nfetch \"$FILES/fabric-server-launch.jar\" \
                 'https://meta.fabricmc.net/v2/versions/loader/{game}/{version}/{FABRIC_INSTALLER}/server/jar'\n"
            );
        }
        AddonLoader::Quilt => {
            return format!(
                "echo 'Installing Quilt…'\nfetch \"$WORK/installer.jar\" 'https://maven.quiltmc.org/repository/release/\
                 org/quiltmc/quilt-installer/{QUILT_INSTALLER}/quilt-installer-{QUILT_INSTALLER}.jar'\n\
                 java -jar \"$WORK/installer.jar\" install server {game} {version} --download-server \
                 --install-dir=\"$FILES\"\n"
            );
        }
        AddonLoader::Neoforge => {
            // The first release was still a copy of Forge, and named like it.
            let (name, full) = if game == "1.20.1" {
                ("forge", format!("{game}-{version}"))
            } else {
                ("neoforge", version.clone())
            };
            format!(
                "fetch \"$WORK/installer.jar\" 'https://maven.neoforged.net/releases/net/neoforged/{name}/{full}/\
                 {name}-{full}-installer.jar'\n"
            )
        }
        _ => {
            let base = "https://maven.minecraftforge.net/net/minecraftforge/forge";
            let full = format!("{game}-{version}");
            // Some releases for old versions have the game's version at the end as well.
            format!(
                "fetch \"$WORK/installer.jar\" '{base}/{full}/forge-{full}-installer.jar' \\\n    \
                 || fetch \"$WORK/installer.jar\" '{base}/{full}-{game}/forge-{full}-{game}-installer.jar'\n"
            )
        }
    };

    format!(
        "echo 'Installing the mod loader, which can take a few minutes…'\n{run}\
         (cd \"$FILES\" && java -jar \"$WORK/installer.jar\" --installServer > \"$WORK/installer.log\" 2>&1) \\\n    \
         || {{ tail -n 40 \"$WORK/installer.log\"; echo 'The mod loader could not be installed.'; exit 1; }}\n"
    )
}

/// The text as one word for the shell, whatever is in it.
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Everything is made ready in `$WORK` first, so a download that fails leaves the server as it was.
const HEADER: &str = r#"# Written by the panel for this modpack.
cd /mnt/server || exit 1
rm -f .modpack
exec > >(tee modpack-install.log) 2>&1
set -eo pipefail
WORK=/mnt/server/.modpack-install
FILES="$WORK/files"
rm -rf "$WORK"
mkdir -p "$FILES"
trap 'code=$?; rm -rf "$WORK"; [ $code -eq 0 ] || echo "The modpack was not installed."; sleep 1; exit $code' EXIT

fetch() {
    curl --fail --silent --show-error --location --globoff --retry 5 --retry-delay 2 --connect-timeout 20 -o "$1" "$2"
}

echo 'Getting the tools ready…'
export DEBIAN_FRONTEND=noninteractive
(apt-get update && apt-get install -y --no-install-recommends curl unzip ca-certificates) > "$WORK/apt.log" 2>&1 \
    || { tail -n 20 "$WORK/apt.log"; exit 1; }
"#;

const DOWNLOAD: &str = r#"(
    cd "$FILES"
    # Without telling which one failed, so what's missing is looked for afterwards.
    curl --fail --silent --show-error --location --globoff --create-dirs --retry 5 --retry-delay 2 \
        --connect-timeout 20 --parallel --parallel-max 10 --config "$WORK/downloads" || true
    failed=0
    while IFS= read -r path; do
        [ -f "$path" ] || { echo "Could not download $path"; failed=1; }
    done < "$WORK/paths"
    [ $failed -eq 0 ]
    [ ! -s "$WORK/sums" ] || sha1sum -c --quiet "$WORK/sums"
)
"#;

const UNPACK: &str = r#"mkdir -p "$WORK/pack"
# 1 is only a warning, such as for a zip made on Windows.
unzip -q -o "$WORK/pack.zip" -d "$WORK/pack" || [ $? -eq 1 ]
chmod -R u+rwX "$WORK/pack"
"#;

const PLACE: &str = r#"echo 'Putting the files in place…'
# Agreeing to Minecraft's EULA is up to the server's owner, whatever the pack ships with.
rm -f "$FILES/eula.txt"
case "$KEEP" in
    nothing)
        find . -mindepth 1 -maxdepth 1 ! -name .modpack-install ! -name modpack-install.log -exec rm -rf {} +
        ;;
    *)
        # Two worlds in one folder would ruin both.
        [ ! -d world ] || rm -rf "$FILES/world"
        [ "$KEEP" != pack ] || [ ! -f server.properties ] || rm -f "$FILES/server.properties"
        ;;
esac
# Left over from another version, these would be loaded too or keep the server from starting.
rm -rf mods coremods libraries .fabric .quilt versions modpack_args.txt modpack_server.jar
rm -f forge-*.jar minecraft_server.*.jar fabric-server-launch.jar quilt-server-launch.jar
cp -a "$FILES/." .
"#;

const ARGUMENTS: &str = r#"cd "$FILES"
args=$(find libraries/net/minecraftforge libraries/net/neoforged -name unix_args.txt 2>/dev/null | head -n 1 || true)
[ -n "$args" ] || { echo 'The mod loader did not say how to start it.'; exit 1; }
cp "$args" modpack_args.txt
cd /mnt/server
"#;

const OLD_FORGE: &str = r#"cd "$FILES"
jar=$(ls forge-*.jar 2>/dev/null | grep -v installer | head -n 1 || true)
[ -n "$jar" ] || { echo 'The mod loader has no jar to start.'; exit 1; }
cp "$jar" modpack_server.jar
cd /mnt/server
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modpacks::{PlanArchive, PlanFile};

    fn plan(loader: AddonLoader, game: &str) -> Plan {
        Plan {
            game_version: game.to_owned(),
            loader,
            loader_version: "1.0".to_owned(),
            java: None,
            files: vec![PlanFile {
                path: "mods/it's a mod.jar".to_owned(),
                url: "https://cdn.modrinth.com/a%20%5B1%5D.jar".to_owned(),
                sha1: Some("a".repeat(40)),
            }],
            archive: Some(PlanArchive {
                url: "https://edge.forgecdn.net/it's.zip".to_owned(),
                sha1: None,
                folders: vec!["it's here".to_owned()],
            }),
            missing: Vec::new(),
        }
    }

    #[test]
    fn each_loader_gets_its_own_start_and_java() {
        for (loader, game, java, end) in [
            (AddonLoader::Fabric, "1.21.1", 21, "-jar fabric-server-launch.jar nogui"),
            (AddonLoader::Quilt, "1.20.1", 17, "-jar quilt-server-launch.jar nogui"),
            (AddonLoader::Neoforge, "26.1", 25, "@modpack_args.txt nogui"),
            (AddonLoader::Forge, "1.12.2", 8, "-jar modpack_server.jar nogui"),
        ] {
            let install = build(&plan(loader, game), Uuid::nil());
            assert_eq!(install.container, format!("eclipse-temurin:{java}-jdk"));
            assert_eq!(install.image, format!("ghcr.io/pterodactyl/yolks:java_{java}"));
            assert!(install.startup.ends_with(end), "{}", install.startup);
        }
    }

    #[test]
    fn odd_names_stay_one_word() {
        let script = build(&plan(AddonLoader::Fabric, "1.20.1"), Uuid::nil()).script;
        assert!(script.contains(r"'https://edge.forgecdn.net/it'\''s.zip'"));
        assert!(script.contains(r"/'it'\''s here'/."));
    }
}
