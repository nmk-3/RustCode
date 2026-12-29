#!/usr/bin/env python3
import pathlib, tarfile
for name in ('ruby-3.4.13.tar.xz','openssl-3.5.10.tar.gz','yaml-0.2.7.tar.gz'):
    with tarfile.open(name) as archive:
        members=archive.getmembers(); roots=set()
        for member in members:
            path=pathlib.PurePosixPath(member.name)
            if path.is_absolute() or '..' in path.parts or not path.parts: raise ValueError('unsafe source path')
            roots.add(path.parts[0])
            if not (member.isfile() or member.isdir() or member.issym() or member.islnk()): raise ValueError('unexpected source type')
        if len(roots)!=1: raise ValueError('unexpected source roots')
        archive.extractall(filter='data')
    print(name,'verified/extracted',len(members),'entries',flush=True)
