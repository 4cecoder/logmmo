//! The dialogue text pool. The pool is one resource-compressed block (kind 1, the LZ with gamma
//! lengths in `resource::decode_resource`) at ROM 0x0879BF2C, with a 65,348-byte output. Its output
//! is UTF-16LE text: one stream of units with no zero unit. Control units are 0x08 (colour, with
//! the next unit as its argument), 0x0A (newline), and 0x0B (end of an entry). See
//! `docs/re/dialogue.md`.

use crate::resource::{ResourceError, decode_resource};

/// The unit that ends a dialogue entry.
pub const ENTRY_END: u16 = 0x0B;
/// The newline unit.
pub const NEWLINE: u16 = 0x0A;

/// One dialogue entry: the units between two `ENTRY_END` units (or the pool ends).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DialogueEntry {
    /// Index of the entry in the pool (inferred: the order of the `ENTRY_END` separators).
    pub id: usize,
    /// Byte offset of the entry's first unit in the decoded pool.
    pub pool_offset: usize,
    /// The entry's units, without the terminating `ENTRY_END`.
    pub units: Vec<u16>,
}

impl DialogueEntry {
    /// The entry as text. Printable ASCII is kept; `NEWLINE` becomes `\n`; every other unit is
    /// written as `{0xNN}` (or `{0xNNNN}` above 0xFF), so control codes stay visible.
    #[must_use]
    pub fn text(&self) -> String {
        format_units(&self.units)
    }
}

/// Decodes the dialogue pool from its resource descriptor (the 8-byte header and the stream, as
/// stored in the ROM at 0x0879BF2C). The output is the raw pool bytes.
///
/// # Errors
/// Fails if the descriptor is not a kind 1 packed resource or its stream is malformed.
pub fn decode_pool(descriptor: &[u8]) -> Result<Vec<u8>, ResourceError> {
    decode_resource(descriptor)
}

/// Splits decoded pool bytes into entries. A trailing empty run is dropped. Each unit is read as
/// little-endian; a trailing odd byte is ignored.
#[must_use]
pub fn split_entries(pool: &[u8]) -> Vec<DialogueEntry> {
    let mut entries = Vec::new();
    let mut units = Vec::new();
    let mut start = 0usize;
    for (index, pair) in pool.as_chunks::<2>().0.iter().enumerate() {
        let unit = u16::from_le_bytes(*pair);
        if unit == ENTRY_END {
            entries.push(DialogueEntry {
                id: entries.len(),
                pool_offset: start,
                units: std::mem::take(&mut units),
            });
            start = (index + 1) * 2;
        } else {
            units.push(unit);
        }
    }
    if !units.is_empty() {
        entries.push(DialogueEntry {
            id: entries.len(),
            pool_offset: start,
            units,
        });
    }
    entries
}

/// Formats units as text: printable ASCII as itself, `NEWLINE` as `\n`, others as `{0xNN}`.
#[must_use]
pub fn format_units(units: &[u16]) -> String {
    let mut text = String::new();
    for &unit in units {
        match unit {
            NEWLINE => text.push_str("\\n"),
            0x20..=0x7E => text.push(char::from(unit as u8)),
            0..=0xFF => text.push_str(&format!("{{0x{unit:02X}}}")),
            _ => text.push_str(&format!("{{0x{unit:04X}}}")),
        }
    }
    text
}

/// The record kind that the sequence runner routes to the text loader (confirmed: the handler table
/// index at record byte +2 is 5 for every text record in the stream at ROM 0x0877C000-0x08780600).
pub const TEXT_RECORD_KIND: u8 = 5;

/// A line in the pool table: the packed operand the text loader reads (confirmed from the table
/// reader at ROM 0x08012230). Bits 0-5 select the pool, bits 6-20 are the start in UTF-16 units, and
/// bits 21-31 are the length in units. The line has no terminator: the loader copies `len` units and
/// writes a zero unit after them, so the length operand is the only end rule.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LineRef {
    /// Index into the pool table (0 to 6).
    pub pool: u8,
    /// Start of the line, in UTF-16 units from the start of the decoded pool.
    pub offset: usize,
    /// Length of the line, in UTF-16 units.
    pub len: usize,
}

impl LineRef {
    /// Unpacks the 32-bit operand word.
    #[must_use]
    pub fn from_word(word: u32) -> Self {
        Self {
            pool: (word & 0x3F) as u8,
            offset: ((word >> 6) & 0x7FFF) as usize,
            len: (word >> 21) as usize,
        }
    }
}

/// Returns the line's units, or `None` if the pool index or the unit range is outside the pool.
#[must_use]
pub fn line_units(pools: &[Vec<u8>], line: LineRef) -> Option<Vec<u16>> {
    let pool = pools.get(usize::from(line.pool))?;
    let start = line.offset.checked_mul(2)?;
    let end = start.checked_add(line.len.checked_mul(2)?)?;
    let bytes = pool.get(start..end)?;
    Some(
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect(),
    )
}

/// The line as text, with control units shown as `{0xNN}` (see `format_units`).
#[must_use]
pub fn line(pools: &[Vec<u8>], line: LineRef) -> Option<String> {
    line_units(pools, line).map(|units| format_units(&units))
}

/// One 8-byte record of a text sequence: `seq` (u16), `kind` (u8), `mode` (u8), and the line
/// operand (u32). The kind is checked to be `TEXT_RECORD_KIND`. `mode` is the byte the loader passes
/// to the box placement (confirmed as a parameter; its meaning per value is open).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextRecord {
    pub seq: u16,
    pub mode: u8,
    pub line: LineRef,
}

/// Reads a text record from the start of `bytes`.
#[must_use]
pub fn text_record(bytes: &[u8]) -> Option<TextRecord> {
    let head = bytes.get(..8)?;
    if head[2] != TEXT_RECORD_KIND {
        return None;
    }
    Some(TextRecord {
        seq: u16::from_le_bytes([head[0], head[1]]),
        mode: head[3],
        line: LineRef::from_word(u32::from_le_bytes([head[4], head[5], head[6], head[7]])),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first 10,304 bytes of the compressed stream at ROM 0x0879BF34, copied from the ROM once.
    /// They produce the first 35,388 pool bytes, which end with entry 20 ("Talk about the ultimate
    /// fighting challenge!" and the rest of its run). The tests never read the ROM.
    const FIXTURE_HEX: &str = concat!(
        "116a002046ca23e81e698f807ae43c128f81f14819601e7931ab61f4f211a02fcc47ea23a7c0701051402fe5e11304ec",
        "ec5d0732c9035015973eb1d002f3a460840c68cdd0181817bc23c091e82464473d4644062c908f8641c8804c409cf730",
        "cc1d01324f89795105931c781ce263134769c455b48c34ec9e071bc7438c668489d66622606c344a1363b5717940bf17",
        "a54e64f9c2ecb60ecf0e78a98ef95148f51c380e0d7643b53048939f4b8164658f43061b824e1c50315f6b9f6cef1930",
        "6769cce665529aac39b0cc47861e03ed7540e608b37c531a3bcdfa4f0bd96ca0d2bcd4ccf69e18eec7637ed0584b504c",
        "ba963c01c61d09c5d12cdd90bdd3acd718c5de1692b60cb5984ec8ac1c0856a082266deb82731799a80ed1c8138f5a21",
        "e689872238619fc842dc87d4c141704e526e921b2f6a5b2730e666322956b424e234eaecffa259ea18b0160aa08f80f3",
        "8d87b23dcc8d8a2c989a87cb8d4cd60a389784ed27b7f01108ae33342a6804d0cab327272a69ac08007d302a251d21c6",
        "8c9a251718cd39f2980444c7ba11ed1471503c1360350c05e348f820234a1624d5c8ad1a92f416c03140ead4b012ae57",
        "5b9edc2c001353dd18b389630022b5da347824d0d0913087cb8a00a8e025b3529d8aa1ade2e1eecda0dc4132cd227343",
        "618c9cb1cacf0579ad9dc3e18b34cc2c1cca9d87cc98886dc560b5909e0039f379a77c49b53848ae2a5d2b1440183736",
        "d993d28a81783ec443a05c133add8e72375d0b36049975907ba6c69ae9c066149a38274367c1b9cb08dc10d0b9330ce5",
        "5a3b3173509294f137173e48d732c09380ca983bd3cdca4d12a64c8bf4f160a529401b0b4d4cdcd68c63b9b66fa951e1",
        "156edc0608809a0a9eb5abc0aac0a2a6bd0951e66c7876148e69dbb8de735f8bc5b8bc08aa50b4d650285b8a3a9ec1a2",
        "23a26c112366388a7f3b3750822978332236f7b1b3802d9de7f4224af5590d7933b3b1b01c395989aeaa65b29d9724d5",
        "4ec0391ab261ae5c94d153e3292e504acb8773db672667cd16254b61221774180a7231ecfa90701f55c66928bbb9b20e",
        "ab989c15d3c9cf05c46901713eaf8dada20c8923c56815f69bdbdab802b11a8b26644569114e3c0c348b9a23cf8469f6",
        "80a83448d7062da0c4ce5e628a5801d8e05d7c4366801c45b88d47b036dcbc3c99a8ddf3db5a6c64d8f9189e98a19dcb",
        "6f513dbb6d4c1e67ea9704cd92625a1a8c7b41ace918815a2908cb1c4c6a28ca17a35839425f837697058bc4e81d8e1a",
        "0ddd73a3a3b5cd6810542842ce20a8c9a0c22d52670ecb7375cc8912e3972e94b19b3b45859a8f9d209c0760701c34e5",
        "1b1b67f1bc8d4fb171bb8c00a728673363b57006674eaf75e499cc4b07c2ccdf5447209b6a656f1016a6038cfa188915",
        "fc5cdd82d7326ac86a9aa9cc29ec2c0a9588b8776377238a95f058996815aadc8dde90bc19cbdd6c9fc3a46d61c31138",
        "98f4ad8a702c296d9a271ca38d9e52f28d78cdb9c66de83cb1995b2c357004059f2e0e5e076e113bfb2c06be62a03266",
        "b82c41cf805613415aa838c09610eec8ae953c7e8d81a830d6dc48950582f4b8ea7e061433b3334a2749ae61e8c98093",
        "ed9885a8201cb3ac51bf519076a7ea1484cc3c7902e796d46925cd1b58c7cb4843b17065398a9e2b0191b0902de3a292",
        "69b8672d88377e8f74b8f498f4bda4805a4573f58123376f30dac30ccc23b7a072353de46038f7b4390f8acf5bc7ce0d",
        "ebde0039a845cac22d172e099592c3d630328f8a64b873111cb3d584c0b9c1707c324c6f41e52414f06496ad9d61b9ca",
        "84734bcaae31a04c682ec3a29245f52c6a9e88ac1da958d7b399d5c659c641854b75cfb90669ee6c75ef0e5e40560cce",
        "9d2bc96507fa2665f37395bfea64c039b7e41c8a9a8b9235a5646d5cee3ed4bc158d4f6587c899abeeb19bba466fa6c6",
        "1c18e5aac56c54e7e66e217b18b06766a222f09a3be4d9861884ce7ca2f7d8add88cc3a6a8cdd1a2a4e924b3d9dbabdd",
        "dd43a7e6d2284dee8a25280af6d80d9c543d2a2220371f6bc9b9d3350adcaa9c7a77312aa97606b0d7e0da58bd12a1dc",
        "95d9acc63b654b8bb453774f053e7a32d7b4766ade84a953c3cf946db5e2e35ce94ccc02a113b751b1df86522815b231",
        "ecc396de5cc3cf8493dd442c52ce69313ba2c5211c45c4895df4de367ce6940ce35b510294aaddbc9db8935a69b133a7",
        "533414e730d838cc6316b95d450e04a450ee246c59dbb9518fe95aa83dced2b66cbcdc2dda3d3c8fb86647a0dc4b9cfc",
        "cd29395e1cd5e21d0bdd20ed75a8d8c8cfb8a845c8bc8cc1841e85b25e1c681618c06bad988a0ac87295b70c6c42545c",
        "351e2b990f0dc8a1d75c07b5287e310239a408608bc792d0a8ad909c724a4f8b17dc8e6358b7f24b0c45a096d2b7ba94",
        "816307caf28cf91c04c16cb839f0131b3fb9e2790e8464306d622aed508a546d9f4b3edbd65cb98c1585cad7ab4e9a87",
        "f085653f6cbd0cdbd68e9f8a19cd41273e841fb1632dbea58bc5142d7723d61a981a93455f59c6e6b9511c9a324d6bcb",
        "562c5987b142f2b484ed2cd350b439ddc27a51c36d0dd83e47c75476e7b1b906cc02a2f22b49e5443fb2f22202dc3538",
        "2c308ae58acf4cb95287e59250912b1d2df39979098a9f2aa64dad45cf0231a24acf4cdeacb2dc3d9454152587b0a2cb",
        "a433d19664290bbfba50a65e7e72d9d9adc472dc4897969c502d972c96d685a556c64cc5c0ca6b04d2a4388b0c6728c6",
        "ee297a3889552128a3a0429a728a2234107761698c94fa30c9cb41a99672350bf7e3bde4729e5c2c757715d663500c47",
        "2016b4473d2a3b002960eee66837efc20e13f865ced9c9ae168fc9a88f07a42cf3ce5c67d3ce2b66d32e23b09436b11c",
        "ca37252b63a543e65d9a775b3656a5ab2dc08ce369fd3d39060d79aced92ce726faf50694dd5c6397822af4e37e148d1",
        "b72ca876198bc9129e14737274313bc512f47906605ccddbb31b27ce1d4b51b571abb8041de3e0335825bf099b301f6b",
        "da19a3ad3cbe8bbb8aa3a0289da8283e865b8076b6053d9fd089df4acb8a4dbd7e61329feca290ede9cbf790e6e1e3ac",
        "ac9c8fca13aade548a8b233722312b57297943f552a0f2b8280faedc42b7c8ec2a9d15ec558643f2407431bfdb25167e",
        "eee0d9296c428953db8edc9010be794aa0fc0265a2f47aa77226ca996f9e4e90a9dcd98029488aed8e11ac8817e31c93",
        "449d812e4fd44bc787f7233fae505139c7b46278c3387613b1cbe8ad08bb5f9776a60b67f768a97770377c6b2c21ba48",
        "cbddbcacaa7416a412020ad50c78cdac1c964a9fdde312a6f364ed1cefdd73a018ac680823572edf62de02a60d4e5db6",
        "303a5da89aa3b5ea714ed6eecab7e0aced9c52a3a2a2cb55b3e2a8cddcc5e615c5b408cf8afda88ceeda22a657870a95",
        "9d75941ae173f916e5bc1f45745c1e76e646e79833997de6d1107cb1c5ee11517af44442cd681db3d89923950e6fea6a",
        "ad899c5c283ea368d7cfb5ad6c213e8ba9c459dcb262a7b533072e060c6cccd7f350d5f94a9aab0caa2c322b102c2b7a",
        "c756f6a31645c2d5b976702898b1ef8109d8dd1bd65178c6c7ebe5c03e140b9a8e4285d36c4355ae2e1e3577a8a23cad",
        "44b9f218e6e0cefdd12a4a3a6b671d6fab724ad4cd2a4e8662d7029b983ac6a77213bf4c01cbc9f89d56a3282f26e12b",
        "d92bcbc93c7d1d8bdb7bf314264ece456adcc2a35f8662a06ec1b1377a9eb85543d151aae1f1ac2ace5c7e547916b997",
        "4bd065416fb1fbe547a35835be5cb9904a998be77074e90c57cec14573ef1e882b9b3c7996a95b6543fa714cba256b95",
        "d1b1ef44199a39b191a9256f74d7baf3b89b5000d9c0a2fc9a69b8ea5518c86e314e08d4edec7683d59b8a9513d9198d",
        "e9bbbe676e4519d94950e9ce1b72e56e71141c3b0c9f6bdabf1c91995a458a5e45e195a1c8cbebe22c79d6a703b2ced1",
        "652c1acf9d52a2d49953145c95cf4e56b17514a430fa3ab683a6cc69e1a222375dd93fc71523a4c457bcab5fb02d9a39",
        "7d142da5945cb90c6e6bdbe7d1c973174967bb507edcbcc5464fc1f3a04cc32e42a08b824995aade6405fbd2a388b95a",
        "786568324548466bf165654a7244667bce9e769d4e63fae738c5c2952e940957ae9d59a8af9ce2e55e0d385ae36c1bcb",
        "64123677a318862b0b9a3b669bf7b03c15a3adb987a6af1e12270e8a57194b8e5de96cc75115b3a5bb3015931dfe5e84",
        "9c97113365f01a5b6e59f0a9b855b35042748dbbbd9173f13d07695f41e576d6a47fd32e79b254316cee6c662fcb9a6d",
        "544552dc8f855bbce5de962e25eee5c6c95364cc703b314f815a5911ecc0556efbe7fb5b2de079418fd15894e563551c",
        "948c5fb8bd3b015d4138d371d8c1780dc80dccfab2384fbe33b68f226cc4dfc6537254e1f4cce4c9d0674f6954986609",
        "c15b425696c6aa541f476071a88a8dc39529ccc5eb757683362e5fcc7015656c1cb7d941e5ec61655516089de465a7c5",
        "c7cf9505c547f99ab8287d0eaef385a8f20b65562c6e3b2260cfc5a83c37bb7ca13c17aee2a28e23002f41b0cb707771",
        "57f198141dab17270f45056eb81b5ab4790c635f45119a41b57ba6dcdd6f238903a02acaaa6824ca9c3ecb9db12c79cb",
        "4d4c9fcf5e5404dcf295ee10afb715b347a7e3957674aecfe6435be7c7cd51bc682faa8d0acaa6e098ba5f2a26a28fca",
        "cea4b4cf5097b142e9623d3f97b1cf9dbabc093cabc82d3a90389a838eb7a7ac12362f2210b062a52a9c33a0448d03b0",
        "c112a0a27212eae44fb39cbce312b3286ade53f7e8902d00cb9f8b9528553f74c82c17bf0fc25cc9c9720a3a12e28b4b",
        "fedcdcce20ba3c47aad8d07c5ab7315fbaf5ce2955af071cfdeb3885b7e0a34c5acdaf53aab77038ae7282e58d8a72a2",
        "e85ec54b83074947ae44a56b8d5b965ed5392b52ae0965c7abcad9dc6e2b0ad0de3b722baf20edd872df932bdde86432",
        "ce23e2ce46ef57518a0b922202e65cd5274b0edea328fc9a2b7a07f7aace19c6e9ea99978d6b9e713c133b0aa97359ea",
        "8ad0cc898eca93a7dda4fddc8f42f4cee2a23368b720a8cec409d02ab26365fae58bdea2b04b9e82847f13065a56f6b4",
        "be1b73710d27c51f5d7832be56740c6a6649957b7dae68572749b914651179151f2b1530274ee7e7225e14bf970e8879",
        "f68d332f045c71d64454bd5bbc07e4514ef950dd16837b37c9b1fac055ba4045637506c8d65ce12e01adeac364b88b9c",
        "32b70ba7c5345c1d56f59405edabc222be0ae5b8c0a96223cb12a3f3e9f3b8b89b91ca29e6b2243c33b7cf33e68ad234",
        "b2aa7433dcc58a96b57c0dee292851378ad82f790a58a574324f922fd2f58b43b388adcb9bf7c2f7b78ac1ec4dc53f47",
        "7a57c1e6ae9c95a9bbc6695b89bd286eb1fce9ac1d8b7b97e7e439909e07ec97497879e85b4cf65909cceccd321d872e",
        "b1907db9c4386548e1b8bacc682f0f9e3f0bcaaa09624f9f4eaa0b1de0dc7568a254c1732e442d73d465e97270dee5ba",
        "3a854c593b065752e3a794c1162567c5e7b351f74f6581718a7de34e33ba329484c67d6849c57b5185b1db056f61f125",
        "71147c65155bb47cf45420dcef141a5d27efa150795394b1571e19c7a3fb1817daee9e17dbdf3f8e55b118385f5c9454",
        "c271666e5ee5a35afe995bfa681f5d26efcb9dc59e7e456bb5fdea435cb9a08c9dda88ae9c97e22b3f76a0abbeae5dd1",
        "aa760ecda08be3e3b7a7ca72a3dcc02e86af5336672d8acea690f993a290b9732e2b1e8bdcc1b9738a82f78bbdb3e8fd",
        "abfaf56cedda695866aba254ef0c8b33cad23c18b19ae180d0be76d378bb704af70e0f63dc2f7657389ad45830f9cab9",
        "be9c95cf5d1b4fca527b6cc971169f576e4365f96f67fb79c7bcafe9d3c7f67c0a5e65a9a08692598cb971513a96a7ae",
        "6dcdcb81b7e4f9e33716b1939a3a57d6b4ab508acae99c26b3b2f9bd16ffdc65178bd9634a87be14fa1635c515987ff4",
        "201a1e97a3f33a8ca17a578582cf4745ae9f09828091b8c758220493b301610856e05cb45dd164636e1525c53aa89585",
        "ce39db8546e958d7ebcad02659c362226950facc8a91bfe411a155138373cc44970179e750ea1611dec5ee81f4915334",
        "04ded180fb185c79cd14feb577342a97e39d9594b7aa8de550fea2d20b800a35ca923177e42c3e0d690a82e2295edfaa",
        "21afa8f47de8d03d929d9e8f2b4a89aebcd02d0054a98a15d6b3eadc1fa37013ec9fc56b4c75d30eedcc5ecc4c417207",
        "cd9b0f653919e7e96369d347c699892aad2855eac092b7a48c8bbb1cb86a5824bf9ae7b842a62859f284a88a2adc40a9",
        "28023363b73a27f6a2f8cc83803304aa0ade4d1cc704ecc32bf5ecd396c5c0b9654171445d5e1e1cd5bb0d69c6172dcf",
        "ca419b85dee7b8e65dddf3f8e6573c064dbd89053d3abaa2290babd2e7c4fc927868ab22f37323bed72bdfc2cc3f76de",
        "065d194a4371f69465117017fe561c34c4ee4a673dad64554e27c0d75dbe3c363a4799d2dc10941b8bcf67e6cfb97b91",
        "47a17a77d1fab8108b81af982758be6b2a8ad3a221f86c62731bbbac2b7707e4ca8f52b78ba7318bc2f5dc8a94155dc5",
        "a126625f3a27c655c309785d4b76132a260d333a622dafca853f1ac9870d290f72110d5559f69ec9856ea5eaa8321631",
        "83f7a2c586b3afdd01cd7c3c2e0a88a25cd773767a8f9dbbbfc4e4bfeb4d1c812f456fe4452b52d75679de5edc656f48",
        "868cd14885c7f1646645b999687667a577b4895945674569798c5c06ab79c4d625e257145b5953971813f1c1bf4c68f8",
        "ef14b05dc651017a16367da67117a56267529ec10295e7ca9505c09977f346c90a5d3ca46e65e89e3ac95255d09184d5",
        "9c17e50b8927ef77cb8da9aa8ccb95ed6429748ba3a18bdebece0581e38a4ecfa3eede3273f23bf6d9c8abb78a1de9ee",
        "b4cc45ecee5c913ba07ecd950b87cbf22809ae74b487d7651a9cba364ad9bf71b08e8633295231e76514a31d7adb95fa",
        "a7286c2ae242a607ed8a9eb25c93a3342c1bcfbaa90f9fbdce8ba2e9312b472f43f02f02bb79f637728b12e12a4ecc72",
        "ae9a77400ffa685e3aaef22d5096b268389ac3ba57fef270ceb2e37cf2e22c08d6a56bdacb37e52f2fb300accb73e428",
        "f12bcf89a3a5f232ad2ca8cf1adebf5c22b33b71e2c5bd8fde5d34e7e485cc4a4d973387c90819253a3503754529fa5d",
        "27ee43f85d71fe7c6697152626e15f26749e2e5f6b7576d8ab5197c79a19f89db2d732b9cfe9d00ad8d79c00d6dc4539",
        "cfcf955b7de612394f77a6e0c9fe26eed6e7dc1db839a2307dbb4af661aa732a5d83ef686351bbeaf63b9fc9c3a4cfa2",
        "798fc62be28ac5b9a2a0ce43ea9c99b3face9dd6f2300a95af9c9d8e8a88320f3a17e62b62a4725f64716cd8d6d998af",
        "bba8a8b9fb7a37685efa283d52b27e7dbb2c2bcf3e735b8a3a7947f1e38f33b4cdfd3907fb0be7dd4dfb3c23b3fce972",
        "a871a3a54e42c5c854b0f4fd256c7df4d8c4af0dc46c2cbfba48c7184ace7266a38fa6343a20b392f2f2b03bbb2c2daf",
        "63f78ac12e2e5babd3bf5cce8b8dce8ef08e62346227cbe2a42817a62e9ad4f860b7d2f786f0bf79b234fd8a8adc77b3",
        "b06c16a148accbc38ec7aaf2d585297b8f4f938a3d2f8b9421eaee6dc704e9381f05ccdf5fbeeb5af967cbd874a57b91",
        "91a151904b0345492e264ed92b9e84aa2bd966b7742cced28bc6abf8b57928723945bffa1edfea82ca95663123f0734a",
        "ca9dddccb13a16a1613b54775cd62a2e3dcbdeeac9f9b3697d2c2fcf75bc12df989f67eae1d2959555beb36558560642",
        "57b131e5c77facc90962ec0c57ef72f6cd172b5a7150c88e911fd5b8523628d75b621e4bd32674954f61fbc9a59a0135",
        "6bcd6872760250eb55cad85fc85d362dc857b80fc56415cd5996149705c245839435dc947495b3d4508b80f09cdff46c",
        "19fbd19325bb9915e81cb8579de56d7f6a954f61a15b9d055997bf8e2215abcafb7235ff432a6b782a4b8133a3f03c46",
        "2c36abb3a86d50bf75a1a8edc953ca56d7bc85417115476bd9f1677bbda1fb9735c54695dc59ac14befee7d46d40cd53",
        "67ce76e61cb7313d31397df01d1599ffa88c517acb84ce899ebd2d7aa10ced4b2be54c375514be1d558d3b9e939cb1b1",
        "c084fcb5bc7ff04a2e63ae94b915a85514835a17055d5c6416b9579e9dc7e47572f246c42843199b4565695777ed16b1",
        "ca15e7e8160e5f469505637d326609d9a7655774721eb195a6e3e741b13b5dd3555eacf4d89d4f613b729f0b0b7bdfaf",
        "8afc976ebce7c6e75f0c6f95d39b27c8a465654ec5167eecfef960fceb2a56c818dc6826eef2b8b8c92a3f0f8ee2344b",
        "2adcc8ad5e977125d585f2fcab751c0612aeeab8d4b8a97884a5ac2fd74a24de115264e2e76a154ebdc7d11b63605616",
        "3b76e66bc2310fded716a3a2be2c0aebab501f98e42b4edb47b4cb832e1fd83b7d298b94306591e05b86cfe2d38f5331",
        "a0d67d1cd47ef0fc517305cd7e066e458af4d9142bff95fb6a43f399c7797b15f39da5c23979677195c7e8955a97c5e5",
        "62f7eb41c7e81f07b31b0b9974e78c1ca54ce7dad91e32976134297dc4246064ab8941502f9c53e4a87721bd964aded1",
        "6c36ab98178bd5ba9abc395154576e0911865116de6791f91417c58efb15a56994ace313ce73a7cffbf374ecfe4d2831",
        "2e5f515ce3599595fdba87e74c461b59f54e20465d2815b7ea42fbf35b3705ab5a884b0dca5a87cfbdcf4ad3dcd5e20c",
        "eb8a22b3fe5578727bdac5b4ce3ede67c6f45c95f4c9d3b22acbf03c508a8272ebe369b8a7637511e0af9d32ecc03d66",
        "d2b248c84d7660916561ce4f6a0bd833542dfa14fa454e3a29dbc559e729d06570e521d825bf8e99e2abe66987a62a27",
        "2ecf852eaa0b3735ea2b676c23fa780f98cac23c2769052c853ea763e0f9ca0be9f9bab77363abe2e93c31ebbe6ab7bd",
        "13e45d994eeaea381c9aaa2cf92a4ac2a86a9c811c8a9add2ce7e42c933aa7d8f84c1f0cd8912a9f551fc6a01ce551d1",
        "3b77a194e510541c676f12567f45ebd976ea03a71faaba3614f8d83973f70ae54fee0ba5df9daa689872743fa7502cce",
        "c43c04138acefa48f5d4a8cf5f0b8362e2682dbe505dc7b3f59153116d5f3c3023f397cdfbfb55eeafcd1f3c33389738",
        "8e6549b58d63f1abff7ba7813d6a2b65ea6aa7ecc3aa680e233e731fff23572346fe28658dba6c2fca7f134ec507638e",
        "7c95256acb504712629036ee89fe66e288ff9ad91989ffcc2e342a90478ea7a546b1aa2c1a770c2ffbe84d8359a8dcd1",
        "02ea8bdcc7f62b2b2ecb822af82af3e64cbbe2a5b2abe83dbb62f532b6342e4e3cf65586a15b55ee4054774fa3f25554",
        "f1705c176e9d6fe5393b97a5556ec9f87736b957fc67c743e45774be87cc558e748e569555ec6c61d53cef43fb2684ec",
        "13bb5cc47523e3322a8a8cbbfaa359e882fa382d92a63b8b3ffe72f52cfbf2390ad23f2e31d3f0cf8bc78e33ce67a22a",
        "ebc86d3513e2d8c38ac8ba7a83a3be7b9414f7e13604e47f3eb34bd4d8ce5327b3fa45cd206e9cd32c6bfe22b70b87aa",
        "622cfeba2cd8d5e973ffb3293fdfda62ba0a3713bf500bcdca2a6a742d62bb5c72cfdcd67627e33fc8380b2b5ad92aca",
        "2a63b5cfe86f5c2434abcbb1f1aede39aa2bddf753bb73042d06af2ccfccfef23873eecabeca552f4bfb6c7069a83277",
        "dacd2a9f1347e53a1515285f777ef9f1f85716a3e9f245ebeeeb306f55d1e6767ff2ace457f3e646781ca766ecd497ec",
        "163e55d1a8d8017a62a1af252b4fcdcae73b0fc9eccbb7b21cfae27c7268ae2cac7bde8e4985b260673bbb7ea62c262b",
        "22e48a122e55aecb3b23f33aed0bd79520ec8bfdb70da8b3ddccab72534bcdc6ba3800aea88fa3a4f4f8ce492c1b63b5",
        "923b76a507b42b5f096b182becb91bd7cb98aaa797f124385fd1545c74c7c7621b5f5636b389659dc7ce76d15754a8fc",
        "a44599f80cee372ff4f72e04afeb62b0cdba3c597d2a2a9b5ac8face58b9e332fa8a43f3f2322a7729120f9e8ed4bbda",
        "ca66f32fabb2e4f9708d8b87cb79fca8a12b43a2cc4fdef7dfc68b8af82c7e2ff06bdcb93d678f56466a0cc6f4ed0b65",
        "26fe02e59c84be28d5db93fa8e26e48f5d155f86ab89b1f8f18f72f3b1bb79f70baf8b573d50fb786844ab5863b7f9b9",
        "a82f4ac0adeb9dcd41ace38d6c1abab2900dddef00ea2a0ff3c88d18babc70edccf92c0f2b14eab2c64d92cf928f53e3",
        "9cc3a65ce7a0b84a284aae7b89f21ca837ef8b4a68ab7e29df92a723dc6d062b5aa7e0e82a3e72aa90a23cf9dc852a0e",
        "a4cec3f2e02bdd97dc5586f61c76e782edae7659164d6a05be5e678ae7047e59789f0bf0417071b11e987f594e53585d",
        "e7ee8e1642c7fc7669c755ee88662c5e6557ddd359f29c07dfe53e5eae3a14b4a3b762b5eee619925d2d9a9016f12add",
        "4acfbe7c5898ae502acbcfebfb9ccdddad3a2a67ac6f9d25e7f0a3415d2c023a9727467dd997e7caf3b6942b45f65405",
        "5d149edfd4f15b585ced56602c4451b247015a5df1679274e5ca96d36c7d4e6ac41fbac7d19d3865ae974c71ad4955b4",
        "5399049576fc67438562d7515140d415f4149587a5c45f5465cd6167c06765600ad4952fac6f7f51ce41f95fd16a5415",
        "4ca5465fcf1b509539035f47276e93f10e452972530b539cc5f2f4cd895b85c7c15964cc2379bf0bce9622289230b232",
        "76e33b65f247a33aed1899fe6cfdf2d8b28ca9f27bca82fa764ad5af8b62f4abaf635fffaa728a9ba42f66b27b5d17a7",
        "7db9da9beb622560a1a3c4ad37a2cf9267eb7d17dc647697f39e9d5f4dc66963d188f497695a2e6c1f37af5954d97950",
        "a56379e4532cf41567ef61a5d691275758d4db4067c71ffbd4407c174ba5697fd12c74f56f16205756d7384dfe256fea",
        "ae0c5cba50da7c958cc9eada6506a5ba749a882b8ba3f7abb32e2a03bdcbdc131c898be9848a56a446f7bb5cd771202e",
        "f6f18c7455356fde4b5f9e0dde55b22775e856fe56f5148ac75f51d8f4173c0de297ee62f9fb1f4776dc564e342355f7",
        "76c7b153dcea9442a46377b3c501707763d739ab5213194f8a378885b78ca8aa8ad6f292773e14bee768682a6f38ce33",
        "cfa4a87262ea52dbf368e933ba6c33ba9aca3c2f683bba8a2b1fc1af7ea304bc393a576e1f87ee68e2a4ad50c7eedcdc",
        "04a9cfcb4e1713b7abb314a8c4eb2c17a4abd88d9cd4cb122cf6b2bf5d13e5751fafa86d83b24429df52e3cb8f23f52e",
        "5f1dd7e4be8a8bf353bad8cf0ec8ff2ccf27b38ad5c64ed8555956549617254f9f4b7816021421d259fefc7158b129ff",
        "45679dd9f0a6fe95bf08d4cbbe73dfc585af63543c6a8fda3a8b85eecadc12a5b76c4bafbbead7b2bac23d40a4cb22a1",
        "a3aade727c333ef28bc3a2abc6684faaaadcd243afaa6d3f0cf9c4a513efaade58d5af732e1b80bfbfa264b80b1dcad0",
        "9ca837bf34a65fe25dbe177ddb652d6e59456ea101d9c7599d8d4065a1742876cc6fe755b60b5f9794c76577085e71de",
        "590ef679ef5d1af2ca25662e4f23f2e75cfa543745f91676d357382d47973b333ade17a5efc97d51b4e76d15c2455e1c",
        "79927e2e15bd85ec5d3a2d67bf3acce5a92a9a937bd5e1a547755151a9d91f25ae1eb3451597085fd6af07cb01f7656e",
        "1991779c7a5f348aa9731de1b423dfe5f31e917f7734355555b8c76dfec529592c46f9fa3101578b47056bd575e216b6",
        "5def9c8df93214abcfdea20ce7ddb83aca5c2fbbf742d9c187abf8b291f92e1bc788ed9c59caf4d57415a747d08973ae",
        "87d545c9b15b779cbd2016ce459958dfd165a973b37ae5115991fb955abf14abeb6a4299bf0a7572d5ad387ea8c1fd2e",
        "ac336ffbae4bb79998f83818fb5599cad36c43fb64a82f1e035f75e1a1f89f15794efcc51439054776e55bce7b45ce0e",
        "75674f9177e41e1cd01d4de10d4d97d34659de9c456df804716a5c95c66a8474477e966ef5cbacfcef43d1d0afa262a1",
        "9d2cda93ca92b48f4d6810eea1d3d0747cc751fa4dd7d936c5cb180557141edfc9988765ab05e017b972341e45150877",
        "5c56ea541ef7d97663d855169ca855c5bbed695f03e4651dfa8bd08a254fb95bf851605403f065db595bddbdbe10f551",
        "c349735f3adad32eb69a77744da98f820a8beaf2c74ada3fe59cfedd156a21f3ac5c9a7457bc3b7f474cd173a054ce74",
        "6283f27dc82d36aabb749fc56edea0f8ce2d47ba758ac1bea2a3ccad09501fc7a5ee5dbe265f97ce985705bbe757ed3c",
        "b6ab3eaccabf79072235739edcedeccba7acfd2bbf4c901abbcc1dc52a999fd6422d35ab0a1f81ffe6999712af7855aa",
        "93627766d986768b45c95ab7753cbfdd087d9e87e6d15bbe337df1a6ae646516906671592b5ff954f355e7144c6b6329",
        "7a33e062738ad5af36dad5bad6eaa89342e23e4b3cfc0ab7ca83ebe2e224a93abb2c39ebb98e72b674eef3209f80fa3c",
        "9e31b83a5c59ddefe9d0dffba5e4a82ea87cad6376cb81eafa381f3eb68b03e2a23e7bf3d4bd8ed20e8afab2e790a82b",
        "9d9db8a29d63a26b6b4ac7cbb8a2bcbdcdebb3043c2b72ca73f4be28383caa8bbf1cd6abab67df9dae6b4ecba38ec2e1",
        "6333cad2427756af330b8daf8d8bd4409eaea330b82b565a2b6ccc14e4a3a4bd7329ce83ff287eefb8ac989a63eefbb5",
        "8e02a77808cc8c8caa2c3ceefe8bc3b7a842662d2331a3d81bf7ace9a83844ea2effcaa106f7ae289c8ec63572b13b0b",
        "64bd2add9fddaea8e215ad74c83c5bef4fc8ae186a9e31280b7567ee2c3cda9dee694ff3aba20cfdd6335a9fb36c5e2e",
        "f8302ce662b77dfca9e398acfa0ab59ca3b592ce3adb9c3a8ddd82e104ebcbc5ca95ba63b582e48e2f01fa0bbf2c622e",
        "fea2f2f6e6f27c0796f5cedde60cdd8a326ccf724efe9881f31cbc7373f760aca0ae888041be8f8664ef13670acbfb2c",
        "5bab2e998a8ad67cab640b9724ce34fd8fdc2a3bce73a43efef2e5b9be8e0a8196ee7853a1a83a4b06e30a9e2e4fc62f",
        "7da82dbcd93b38fdbb8760f7e65af6977c154f6a57474ea2d5cdbb1bf1e5c54ea1d7677be660f59c1be37057fe774f4b",
        "f168e6944c42118d3ebe9377883b46e0cbb7f54c933acf8c2c7b2a9fd29ddfafb4639bd87232722765f90ed977aeab9e",
        "8ccb96727666325cbe6329baf00b765facae9c42f195e1dcbb1d175b143e5dd14ed9735d5db43fd7f5c561d1af7f3cb4",
        "59cc7439cd7bf454579433d5aa0cf3f8abf3fcb8ddab7c1a2c152a5f2f8f9afaaecf83e4e2ee681162f48ff3bc70e8ca",
        "3be5b2a32b1fd3aa8dab72371cacaad852e6fea8cc62e68a16b18b85285e6fdcb64e543a76532fe28e726f434cc8a019",
        "4b5470ebc9d23960c649dcccdcd7663bdcbddbac16a9c538947158d9303c46d4c6eeded423529f62d9e2d6e7b95a3973",
        "97676dd75da897317915979b53b1db21c4d447c15674fcd9a15b025e5794a1d573759e3272d1c7fbc509597d78b133ff",
        "4c75ba12dd3014a544c7d41419d957ae9cb55fc771dbd72e98277eaa2f10baa1be2c7e2a192edb8a1953e24a3a1de35a",
        "380541b915c56c95ffb5ba96ee26c6650045de805a25754bef6214bf2b684e8ff4cf15f900e8f302ed0f07f38f8b8b5d",
        "2e23f12ece88723ed22d1c3a150ce6b79e85b90be235b84a150a95efe50b517773794a76c4fce589f9e0747928a7c4d7",
        "47495a552855cee9ed67759e5396d6bc4ee0dfd54ec17af2989cf5e70b89eeba75bc3f7473ab0bb582f73e3eecb9b88c",
        "cb23a5bacdf29d8f7c732e5fe5f334eca9bb7007e8c5c2e53b5ecebafed66d0cdb2b77a62b253a9ff2cd843e3697f0ab",
        "77038e36cc9dfb9ba0da30ed66fd4d2224c84d2bffa14bcf938219929404f7050d1ca460122ec92051f85f26bc74dfb4",
        "0454b17bb6b1d7f1c5837877e8bc20f7bee1585f15d35055d2f1eef66e699fe978479353fb176a3bd0bdd35969f84709",
        "ade5d759ffb9241fdb19c7e6f160561755b60cf51ac5a1720e9fbb1033a0aa7a2b0b8e8ebaa3ccedddbb6c11b1ae70cb",
        "a2a48e42ce92f4cbbef2ddac82ef3c2a66a6eb4c8ec6bf79a37dbc7cd7aad28d8ce93f4a88bd2be70e85fee2ca9e9d3a",
        "d2392cab9aa7d8acc78a63a30f8bae1c9cb6f63ed5c4ed4cf7cba15b572e9ff7753e097f189fcde97feecbb9a01c3951",
        "f17acd7bdb39791d3c8e55bd1639f17d9cb95bcaf4af2a1ef8ba723383b2ced5ed15f9ced3f2ab7e2a7dbecff52c282f",
        "665d1b27d6271f2c057765c05e3a5c142985687fc66171d7fefd728893f7d1204ff5cc1d399b550c78361f555745ec1b",
        "f1779601252f4771fd5a6e548dc5e7dfded3f0bf2c48bbab6fd52e7d2b5117a7e27fc1dba2ea2a2e71aecfc370e87e39",
        "c3f4afa8caa6a48be8ce53f01deff3193aaafa25f2f5aa38a6f40aa77c47a48e8e8acbaa423952aad56340fbcc113d4b",
        "ab4ae795f9ae5dc6d3a1e8a92be3b58ec03337b1a57c48ff6e348ba37902bf45",
    );

    fn fixture_bytes() -> Vec<u8> {
        let hex: String = FIXTURE_HEX.chars().filter(|c| !c.is_whitespace()).collect();
        let digits = hex.as_bytes();
        digits
            .as_chunks::<2>()
            .0
            .iter()
            .filter_map(|pair| {
                let text = std::str::from_utf8(pair).ok()?;
                u8::from_str_radix(text, 16).ok()
            })
            .collect()
    }

    fn fixture_descriptor() -> Vec<u8> {
        let mut descriptor = vec![1, 0, 0, 0];
        descriptor.extend_from_slice(&35_388u32.to_le_bytes());
        descriptor.extend(fixture_bytes());
        descriptor
    }

    #[test]
    fn decodes_the_first_entries_from_the_compressed_stream() {
        let pool = decode_pool(&fixture_descriptor()).unwrap();
        assert_eq!(pool.len(), 35_388);
        let entries = split_entries(&pool);
        assert_eq!(entries.len(), 21);
        assert!(
            entries[0]
                .text()
                .starts_with("The magic of the Lazarus Crystal restores your life-force!")
        );
        assert_eq!(entries[0].pool_offset, 0);
    }

    #[test]
    fn reproduces_the_talk_about_line_from_the_rom_stream() {
        let pool = decode_pool(&fixture_descriptor()).unwrap();
        let entries = split_entries(&pool);
        let entry = &entries[20];
        assert_eq!(entry.id, 20);
        assert_eq!(entry.pool_offset, 0x79E2);
        assert!(
            entry.text().starts_with(
                "Talk about the ultimate fighting challenge!I have to tell you, Goku..."
            )
        );
        assert!(entry.text().contains("Grand Kai"));
    }

    #[test]
    fn splits_on_the_entry_end_unit_and_drops_a_trailing_empty_run() {
        let pool = [b'A', 0, ENTRY_END as u8, 0, b'B', 0, ENTRY_END as u8, 0];
        let entries = split_entries(&pool);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].pool_offset, 4);
        assert_eq!(entries[1].text(), "B");
    }

    #[test]
    fn formats_newlines_and_control_units() {
        assert_eq!(
            format_units(&[0x41, NEWLINE, 0x08, 0x07, 0x42, 0x1234]),
            "A\\n{0x08}{0x07}B{0x1234}"
        );
    }

    #[test]
    fn rejects_an_unknown_descriptor_kind() {
        assert!(decode_pool(&[9, 0, 0, 0, 0, 0, 0, 0]).is_err());
    }

    /// The record at ROM 0x087804C0 (frame 5912, the line on screen at frame 6000), copied once.
    const LISTEN_RECORD: [u8; 8] = [0x06, 0x00, 0x05, 0x02, 0x00, 0xFD, 0x8E, 0x09];

    #[test]
    fn unpacks_the_text_record_at_rom_0x087804c0() {
        let record = text_record(&LISTEN_RECORD).unwrap();
        assert_eq!(record.seq, 6);
        assert_eq!(record.mode, 2);
        assert_eq!(
            record.line,
            LineRef {
                pool: 0,
                offset: 15_348,
                len: 76
            }
        );
    }

    #[test]
    fn a_record_of_another_kind_is_not_text() {
        let mut record = LISTEN_RECORD;
        record[2] = 4;
        assert_eq!(text_record(&record), None);
        assert_eq!(text_record(&LISTEN_RECORD[..7]), None);
    }

    #[test]
    fn the_record_line_is_the_text_on_screen_at_frame_6000() {
        let pools = vec![decode_pool(&fixture_descriptor()).unwrap()];
        let record = text_record(&LISTEN_RECORD).unwrap();
        assert_eq!(
            line(&pools, record.line).unwrap(),
            "Listen, King Kai, can't you run any faster? We're not making very good time!"
        );
    }

    #[test]
    fn a_line_is_addressed_by_offset_and_length_not_by_a_separator() {
        let pools = vec![decode_pool(&fixture_descriptor()).unwrap()];
        let talk = LineRef {
            pool: 0,
            offset: 0x79E2 / 2,
            len: 43,
        };
        assert_eq!(
            line(&pools, talk).unwrap(),
            "Talk about the ultimate fighting challenge!"
        );
        let units = line_units(&pools, talk).unwrap();
        assert_eq!(units.len(), 43);
    }

    #[test]
    fn a_line_outside_the_pool_is_none() {
        let pools = vec![vec![0u8; 16]];
        assert_eq!(
            line(
                &pools,
                LineRef {
                    pool: 1,
                    offset: 0,
                    len: 1
                }
            ),
            None
        );
        assert_eq!(
            line(
                &pools,
                LineRef {
                    pool: 0,
                    offset: 7,
                    len: 2
                }
            ),
            None
        );
    }
}
