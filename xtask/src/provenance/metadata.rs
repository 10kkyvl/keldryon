//! Only these previously reviewed normalized npm metadata runs are exempt.
//! Peer requirements, lightningcss targets and shared Markdown dependencies.
pub(super) fn accepted(peer: &str) -> &'static [&'static str] {
    match peer {
        "heroiclabs/nakama-js/package-lock.json" => &[
            "2dfcf09eedfd4cd08edf6a7d862bc3844ada7688026be4a174ca87f7094adc77",
            "312b3efaf8160e4d08b52d7a863f133c1d9b2ca2818dfa4531f61a397be5e0ae",
            "4e42727954a1f574965630bc048a9912508266045ec4fc28088e96508a24824b",
            "6cab7f5c413dd22dc30b0418cc29f59d1150358f7b05825a8724f5aa40a2d8ff",
            "6d4d6488c177a5740fdac2c96c8655f1b9e921a2f02449151e03c38933c15ebb",
            "7c9fdf0699d2eabddb2fe98f09c72fdf7bfc6da103cfafa656c6e8258e78905e",
            "7f01ae3dbb79b7b70cc2bd43104bfeecc1d116ac8c427ae1dc67816d4080583f",
            "8091de2c100ce2cb419bef71010a5adb051c2720103b39912fdd8d3da907e116",
            "b68c7a624c0a5eb2f0306001dc9413332a96151b5979de2c6234c1927ad600d9",
            "bcbff72191e6e777809eb015e583cde0f8d57b585803b848aa1b10271a8f1f8e",
            "be199ae8b3f687b8e8071f399cd0a800b8a33741849ee8a6ba3365cab5cdf7af",
            "e7d52da48b346f2189e3e26bd9e772ac150e204803dbbd7826b8934fef8d1bab",
            "f0d82d7cadcd6373d25cc8cab54080abe0b95be508d7a27f96dd8260cf431588",
        ],
        "panva/oauth4webapi/package-lock.json" | "panva/openid-client/package-lock.json" => &[
            "4887551c14bb7cdfe099e2023dea923c1a3d01fefaddced7dc2d33164883fea5",
            "48d4bd9866de5d654877877a8cbcc5deeb64d749746562415dedf24cd7d6be6a",
            "7e4f4e049868a620f0e731e4148280af8fe72c96b88ef8ae444bc511d92407f2",
            "912aba5e353d8650a3f825ee93d43aac3adad30f5517b816723b8da4f63e3615",
            "9bbf17b4424728f6a195a23940d14928c67a49065df0f79fbfecfa9892f4da7c",
            "b8021772d9d9c450a7efa3a4bad70308a7162dcb4bf15dae3d43c96c34da774a",
        ],
        "sveltejs/kit/packages/kit/package.json" => {
            &["92a2740b17b647152e737dc26cb38a15ed0743a2621c8ae5f571e5ffa94cab09"]
        }
        "sveltejs/kit/pnpm-lock.yaml" | "colyseus/colyseus/pnpm-lock.yaml" => &[
            "2a109bc3542dcb30f1d5aba3a539c819e7c76519a7d1a5c77ea0a73173ea0940",
            "d0a6014d8ebe6e7ad56e06e191172bdbe19896b15bb816c18d23334ce3e3f389",
        ],
        _ => &[],
    }
}
