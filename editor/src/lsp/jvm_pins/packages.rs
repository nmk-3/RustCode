// Generated from official archives verified against their published checksums.
const JDTLS: Package = Package {
    id: "jdtls-1.64.0",
    asset: AssetInfo {
        name: "jdt-language-server-1.64.0-202612071418.tar.gz",
        url: "https://download.eclipse.org/jdtls/milestones/1.64.0/jdt-language-server-1.64.0-202612071418.tar.gz",
        bytes: 50600952,
        sha256: "3621cbc4649c676873676bfde8bcf07bf3ed08da19e04bd98ab8aff5debdf6fd",
    },
    files: include_str!("jdtls.tsv"),
    aliases: "",
    zip: false,
};
const JAVA_LINUX: Package = Package {
    id: "corretto-25.0.5.1.2",
    asset: AssetInfo {
        name: "amazon-corretto-25.0.5.1.2-linux-x64.tar.gz",
        url: "https://corretto.aws/downloads/resources/25.0.5.1.2/amazon-corretto-25.0.5.1.2-linux-x64.tar.gz",
        bytes: 227583649,
        sha256: "8d2be3f035dbdb7f7475e2f7009b7dc20683bfc351ad41064218c8de596c9644",
    },
    files: include_str!("java-linux.tsv"),
    aliases: "",
    zip: false,
};
const JAVA_WIN: Package = Package {
    id: "corretto-25.0.5.1.2",
    asset: AssetInfo {
        name: "amazon-corretto-25.0.5.1.2-windows-x64-jdk.zip",
        url: "https://corretto.aws/downloads/resources/25.0.5.1.2/amazon-corretto-25.0.5.1.2-windows-x64-jdk.zip",
        bytes: 222137952,
        sha256: "7536e55e8cd5f43ad2f91ece72255afb55cd1d467406c3019c49f518675ce24f",
    },
    files: include_str!("java-win.tsv"),
    aliases: "",
    zip: true,
};
const JAVA_MAC_X64: Package = Package {
    id: "corretto-25.0.5.1.2",
    asset: AssetInfo {
        name: "amazon-corretto-25.0.5.1.2-macosx-x64.tar.gz",
        url: "https://corretto.aws/downloads/resources/25.0.5.1.2/amazon-corretto-25.0.5.1.2-macosx-x64.tar.gz",
        bytes: 221154419,
        sha256: "e511959cc5a403d47a126925bf5c359a8bec73d7fe486a633b83c336bfa850a5",
    },
    files: include_str!("java-mac-x64.tsv"),
    aliases: "",
    zip: false,
};
const JAVA_MAC_ARM64: Package = Package {
    id: "corretto-25.0.5.1.2",
    asset: AssetInfo {
        name: "amazon-corretto-25.0.5.1.2-macosx-aarch64.tar.gz",
        url: "https://corretto.aws/downloads/resources/25.0.5.1.2/amazon-corretto-25.0.5.1.2-macosx-aarch64.tar.gz",
        bytes: 218468165,
        sha256: "e81e71c375ae39b85f509d31d17e74edc8e4fd7277c375c7b4b77fe26f73f233",
    },
    files: include_str!("java-mac-arm64.tsv"),
    aliases: "",
    zip: false,
};
const CSHARP_LS: Package = Package {
    id: "csharp-ls-0.30.0",
    asset: AssetInfo {
        name: "csharp-ls.0.30.0.nupkg",
        url: "https://api.nuget.org/v3-flatcontainer/csharp-ls/0.30.0/csharp-ls.0.30.0.nupkg",
        bytes: 22339748,
        sha256: "51ef23b9134d2c046bbc0cad7f2e11a2e0256fdbd85d3c146759ba9a25754f12",
    },
    files: include_str!("csharp-ls.tsv"),
    aliases: "",
    zip: true,
};
const DOTNET_LINUX: Package = Package {
    id: "dotnet-sdk-11.0.101",
    asset: AssetInfo {
        name: "dotnet-sdk-11.0.101-linux-x64.tar.gz",
        url: "https://builds.dotnet.microsoft.com/dotnet/Sdk/11.0.101/dotnet-sdk-11.0.101-linux-x64.tar.gz",
        bytes: 211478232,
        sha256: "1cd08a89c9ec94222d3f2fdcc20afa744e1350c3d1f05f491eb294b3a6ccaef4",
    },
    files: include_str!("dotnet-linux.tsv"),
    aliases: include_str!("dotnet-linux.aliases.tsv"),
    zip: false,
};
const DOTNET_WIN: Package = Package {
    id: "dotnet-sdk-11.0.101",
    asset: AssetInfo {
        name: "dotnet-sdk-11.0.101-win-x64.zip",
        url: "https://builds.dotnet.microsoft.com/dotnet/Sdk/11.0.101/dotnet-sdk-11.0.101-win-x64.zip",
        bytes: 337986752,
        sha256: "de706aea182b1552e652f6e8827ccf0b8d6ee3e6ab52f924df6b2aebc34286e2",
    },
    files: include_str!("dotnet-win.tsv"),
    aliases: "",
    zip: true,
};
const DOTNET_MAC_X64: Package = Package {
    id: "dotnet-sdk-11.0.101",
    asset: AssetInfo {
        name: "dotnet-sdk-11.0.101-osx-x64.tar.gz",
        url: "https://builds.dotnet.microsoft.com/dotnet/Sdk/11.0.101/dotnet-sdk-11.0.101-osx-x64.tar.gz",
        bytes: 210524664,
        sha256: "e46906134bc066ddc2a4633ef337e46a73d8c4254d6e48a7d04f564efe9ef8b9",
    },
    files: include_str!("dotnet-mac-x64.tsv"),
    aliases: include_str!("dotnet-mac-x64.aliases.tsv"),
    zip: false,
};
const DOTNET_MAC_ARM64: Package = Package {
    id: "dotnet-sdk-11.0.101",
    asset: AssetInfo {
        name: "dotnet-sdk-11.0.101-osx-arm64.tar.gz",
        url: "https://builds.dotnet.microsoft.com/dotnet/Sdk/11.0.101/dotnet-sdk-11.0.101-osx-arm64.tar.gz",
        bytes: 201069458,
        sha256: "16e112174b7fb592eee2d0acd1c1cc9191ff4f365fc1b16fb6c2f55ea82de041",
    },
    files: include_str!("dotnet-mac-arm64.tsv"),
    aliases: include_str!("dotnet-mac-arm64.aliases.tsv"),
    zip: false,
};
const KOTLIN_LINUX: Package = Package {
    id: "kotlin-lsp-271.6135.0",
    asset: AssetInfo {
        name: "kotlin-server-271.6135.0.tar.gz",
        url: "https://download.jetbrains.com/language-server/kotlin-server/271.6135.0/kotlin-server-271.6135.0.tar.gz",
        bytes: 379959714,
        sha256: "e0407b58bd94622dad6ceb8752cb146b970fdaa12ee6ea8d34d36a1b1f9fd08d",
    },
    files: include_str!("kotlin-linux.tsv"),
    aliases: include_str!("kotlin-linux.aliases.tsv"),
    zip: false,
};
const KOTLIN_WIN: Package = Package {
    id: "kotlin-lsp-271.6135.0",
    asset: AssetInfo {
        name: "kotlin-server-271.6135.0.win.zip",
        url: "https://download.jetbrains.com/language-server/kotlin-server/271.6135.0/kotlin-server-271.6135.0.win.zip",
        bytes: 373689667,
        sha256: "2f64aa45b87fc5defde63ca67c1bd63eda582a4b2c352f39901201ebc6316e0f",
    },
    files: include_str!("kotlin-win.tsv"),
    aliases: "",
    zip: true,
};
const KOTLIN_MAC_X64: Package = Package {
    id: "kotlin-lsp-271.6135.0",
    asset: AssetInfo {
        name: "kotlin-server-271.6135.0.sit",
        url: "https://download.jetbrains.com/language-server/kotlin-server/271.6135.0/kotlin-server-271.6135.0.sit",
        bytes: 372512259,
        sha256: "cce783ac0fc597393cbe50b5fc932be447ce08416f7e128ab966d55b3bf9cc5f",
    },
    files: include_str!("kotlin-mac-x64.tsv"),
    aliases: include_str!("kotlin-mac-x64.aliases.tsv"),
    zip: true,
};
const KOTLIN_MAC_ARM64: Package = Package {
    id: "kotlin-lsp-271.6135.0",
    asset: AssetInfo {
        name: "kotlin-server-271.6135.0-aarch64.sit",
        url: "https://download.jetbrains.com/language-server/kotlin-server/271.6135.0/kotlin-server-271.6135.0-aarch64.sit",
        bytes: 370558528,
        sha256: "12292300886d9c796b7fa85aebf9d20ad48817777f5e236c287f0a3bb092cb9e",
    },
    files: include_str!("kotlin-mac-arm64.tsv"),
    aliases: include_str!("kotlin-mac-arm64.aliases.tsv"),
    zip: true,
};
