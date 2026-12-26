const ja = {
  translation: {
    ok: 'OK',
    edit: '編集',
    delete: '削除',
    actions: '操作',
    retry: 'もう一度試す',
    total: '{{total}}件中 {{from}}-{{to}}件',
    login: {
      button: 'ログイン',
      first: '最初のログインは',
      new: '自分のパスワードを決めてください。最初のパスワードは使えなくなります。',
      forgot: 'パスワードを忘れた',
      reset1: 'ほかのユーザーが、ユーザー一覧で新しいパスワードを設定できます。',
      reset2:
        '誰もログインできないときは、NanoKVMにSSHで接続し、ファイルの"users"の中身を{}に変えます。最初のログインはadmin / adminに戻ります。デバイスは残ります。'
    },
    devices: {
      title: 'デバイス一覧',
      device: 'デバイス',
      address: 'IPアドレス',
      remark: '備考',
      status: '状態',
      source: '追加方法',
      lastSeen: '最終確認',
      online: 'オンライン',
      offline: 'オフライン',
      checking: '確認中',
      taken: '別の機器が応答',
      takenHint:
        'このIPアドレスは、別の機器のものになっています。もう一度デバイスを探すか、アドレスを直してください。',
      manual: '手動',
      discovered: '自動検出',
      search: 'IP、mDNS、MAC、備考',
      discover: 'デバイスを探す',
      add: 'デバイスを追加',
      edit: 'デバイスを編集',
      refresh: '今すぐ確認',
      visit: '開く',
      confirmDelete: '{{name}}を一覧から削除しますか?',
      noAddress: 'IPアドレスを入力してください',
      empty: 'デバイスはまだありません。探すか、IPアドレスで追加してください。',
      found: '{{found}}台見つかりました(新規{{added}}台)',
      notFound: '応答したNanoKVMはありません',
      notFoundHint:
        '各NanoKVMのデバイス設定でmDNSを有効にしてください。別のネットワークにあるデバイスは手動で追加してください。'
    },
    users: {
      title: 'ユーザー一覧',
      name: 'ユーザー名',
      password: 'パスワード',
      phone: '電話番号',
      email: 'メール',
      created: '作成日時',
      search: 'ユーザー名',
      add: 'ユーザーを追加',
      edit: 'ユーザーを編集',
      refresh: '更新',
      confirmDelete: 'ユーザー{{name}}を削除しますか?',
      newPassword: '新しいパスワード',
      keepPassword: '変えないときは空のまま',
      confirmPassword: '新しいパスワード(確認)',
      noName: 'ユーザー名を入力してください',
      noPassword: 'パスワードを入力してください',
      differentPassword: 'パスワードが一致しません'
    },
    account: {
      title: 'アカウント',
      change: '変更',
      changePassword: 'パスワードを変更',
      changed: 'パスワードを変更しました',
      language: '言語',
      logout: 'ログアウト',
      confirmLogout: 'ログアウトしますか?'
    },
    view: {
      title: '表の設定',
      large: '広い',
      middle: '標準',
      small: '狭い'
    },
    errors: {
      login: 'ユーザー名またはパスワードが違います',
      wait: 'ログインの失敗が続きました。{{minutes}}分後にもう一度試してください。',
      password: 'パスワードは8文字以上にしてください',
      user: 'このユーザー名は使えません',
      user_taken: 'このユーザー名は使われています',
      last_user: '最後のユーザーは削除できません',
      address: 'デバイスのIPアドレスではありません',
      address_taken: 'このIPアドレスは一覧にあります',
      name: 'ホスト名ではありません',
      mac: 'MACアドレスではありません',
      text: '文字が多すぎるか、使えない文字があります',
      gone: 'ほかのユーザーがすでに削除しています',
      storage: '保存できません。NanoKVMの空き容量を確認してください。',
      internal: 'NanoKVMでエラーが起きました。理由はkvmadmin.serviceのログにあります。',
      origin:
        'サーバーが、このページを自分のものと認めません。リバースプロキシは、Hostヘッダーを変えずに渡す必要があります。',
      unexpected: 'サーバーから予期しない返事がありました(HTTP {{status}})',
      network: 'NanoKVM Adminが応答しません'
    }
  }
};

export default ja;
